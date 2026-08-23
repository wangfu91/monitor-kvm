// SPDX-License-Identifier: GPL-3.0-only

use std::io::{Read, Write};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, TransportState, params::NoiseParams};
use uuid::Uuid;

use crate::error::{AppError, Result};

use super::{
    PlatformKind,
    identity::MonitorFingerprint,
    key_store::PeerTrust,
    pairing::{AGENT_PROTOCOL_VERSION, DUALUP_PROFILE_ID},
    settings::PicturePosition,
};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
const MAX_HANDSHAKE_FRAME: usize = u16::MAX as usize;
const MAX_PLAINTEXT: usize = 60 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticKeypair {
    private: [u8; 32],
    public: [u8; 32],
}

impl StaticKeypair {
    pub fn generate() -> Result<Self> {
        let params: NoiseParams = NOISE_PATTERN
            .parse()
            .map_err(|error| AppError::Protocol(format!("parse Noise parameters: {error}")))?;
        let keypair = Builder::new(params)
            .generate_keypair()
            .map_err(|error| AppError::Protocol(format!("generate Noise keypair: {error}")))?;
        Self::from_private_and_public(&keypair.private, &keypair.public)
    }

    pub fn from_private_and_public(private: &[u8], public: &[u8]) -> Result<Self> {
        let private: [u8; 32] = private.try_into().map_err(|_| {
            AppError::ConfigInvalid("Noise private key must contain 32 bytes".into())
        })?;
        let public: [u8; 32] = public.try_into().map_err(|_| {
            AppError::ConfigInvalid("Noise public key must contain 32 bytes".into())
        })?;
        Ok(Self { private, public })
    }

    pub fn private_bytes(&self) -> &[u8; 32] {
        &self.private
    }

    pub fn public_bytes(&self) -> &[u8; 32] {
        &self.public
    }

    pub fn public_key_string(&self) -> String {
        public_key_string(&self.public)
    }

    pub fn instance_id(&self) -> Uuid {
        let mut hasher = Sha256::new();
        hasher.update(b"monitor-kvm/agent-instance/v1\0");
        hasher.update(self.public);
        let digest = hasher.finalize();
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Uuid::from_bytes(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerHello {
    pub protocol_version: u32,
    pub instance_id: Uuid,
    pub platform: PlatformKind,
    pub profile_id: String,
    pub monitor_fingerprint: MonitorFingerprint,
}

impl PeerHello {
    pub fn new(
        instance_id: Uuid,
        platform: PlatformKind,
        monitor_fingerprint: MonitorFingerprint,
    ) -> Self {
        Self {
            protocol_version: AGENT_PROTOCOL_VERSION,
            instance_id,
            platform,
            profile_id: DUALUP_PROFILE_ID.into(),
            monitor_fingerprint,
        }
    }

    pub fn validate_for(
        &self,
        local_platform: PlatformKind,
        expected_fingerprint: &MonitorFingerprint,
    ) -> Result<()> {
        if self.protocol_version != AGENT_PROTOCOL_VERSION {
            return Err(AppError::Protocol(format!(
                "peer protocol version {} is incompatible with {}",
                self.protocol_version, AGENT_PROTOCOL_VERSION
            )));
        }
        if !local_platform.is_opposite(self.platform) {
            return Err(AppError::Protocol(
                "v1 peer must use the opposite supported operating system".into(),
            ));
        }
        if self.profile_id != DUALUP_PROFILE_ID {
            return Err(AppError::Protocol(format!(
                "peer monitor profile {:?} is unsupported",
                self.profile_id
            )));
        }
        if &self.monitor_fingerprint != expected_fingerprint {
            return Err(AppError::Protocol(
                "peer does not report the same monitor fingerprint".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffDirection {
    TopToBottom,
    BottomToTop,
}

impl HandoffDirection {
    pub const fn from_source(position: PicturePosition) -> Self {
        match position {
            PicturePosition::Top => Self::TopToBottom,
            PicturePosition::Bottom => Self::BottomToTop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AgentMessage {
    Heartbeat {
        ready: bool,
        position: Option<PicturePosition>,
        sequence: u64,
    },
    Preview {
        handoff_id: Uuid,
        normalized_x: f64,
        direction: HandoffDirection,
    },
    CancelPreview {
        handoff_id: Uuid,
    },
    PrepareHandoff {
        handoff_id: Uuid,
        normalized_x: f64,
        direction: HandoffDirection,
    },
    Prepared {
        handoff_id: Uuid,
    },
    SwitchResult {
        handoff_id: Uuid,
        changed: bool,
        uncertain: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustDecision {
    FirstContact,
    Trusted,
}

pub fn public_key_string(key: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(key)
}

pub fn verify_peer_trust(
    instance_id: Uuid,
    remote_public_key: &[u8],
    saved: Option<&PeerTrust>,
) -> Result<TrustDecision> {
    let encoded = public_key_string(remote_public_key);
    match saved {
        None => Ok(TrustDecision::FirstContact),
        Some(saved) if saved.instance_id == instance_id && saved.public_key == encoded => {
            Ok(TrustDecision::Trusted)
        }
        Some(_) => Err(AppError::Protocol(
            "the saved peer key changed; reset the paired computer before reconnecting".into(),
        )),
    }
}

pub struct SecureTransport<S> {
    stream: S,
    noise: TransportState,
    remote_hello: PeerHello,
    remote_public_key: [u8; 32],
}

impl<S> SecureTransport<S> {
    pub fn remote_hello(&self) -> &PeerHello {
        &self.remote_hello
    }

    pub fn remote_public_key(&self) -> &[u8; 32] {
        &self.remote_public_key
    }
}

impl<S: Read + Write> SecureTransport<S> {
    pub fn send(&mut self, message: &AgentMessage) -> Result<()> {
        let plaintext = serde_json::to_vec(message)
            .map_err(|error| AppError::Protocol(format!("serialize peer message: {error}")))?;
        if plaintext.len() > MAX_PLAINTEXT {
            return Err(AppError::Protocol("peer message is too large".into()));
        }
        let mut ciphertext = vec![0u8; plaintext.len() + 16];
        let written = self
            .noise
            .write_message(&plaintext, &mut ciphertext)
            .map_err(|error| AppError::Protocol(format!("encrypt peer message: {error}")))?;
        ciphertext.truncate(written);
        write_u32_frame(&mut self.stream, &ciphertext)
    }

    pub fn receive(&mut self) -> Result<AgentMessage> {
        let ciphertext = read_u32_frame(&mut self.stream, MAX_PLAINTEXT + 16)?;
        let mut plaintext = vec![0u8; ciphertext.len()];
        let read = self
            .noise
            .read_message(&ciphertext, &mut plaintext)
            .map_err(|error| AppError::Protocol(format!("decrypt peer message: {error}")))?;
        plaintext.truncate(read);
        serde_json::from_slice(&plaintext)
            .map_err(|error| AppError::Protocol(format!("parse peer message: {error}")))
    }
}

pub fn initiate<S: Read + Write>(
    mut stream: S,
    keypair: &StaticKeypair,
    local_hello: &PeerHello,
) -> Result<SecureTransport<S>> {
    let mut handshake = handshake_state(keypair, true)?;
    write_handshake(&mut stream, &mut handshake, &())?;
    let remote_hello: PeerHello = read_handshake(&mut stream, &mut handshake)?;
    write_handshake(&mut stream, &mut handshake, local_hello)?;
    finish_handshake(stream, handshake, remote_hello)
}

pub fn respond<S: Read + Write>(
    mut stream: S,
    keypair: &StaticKeypair,
    local_hello: &PeerHello,
) -> Result<SecureTransport<S>> {
    let mut handshake = handshake_state(keypair, false)?;
    let _: serde_json::Value = read_handshake(&mut stream, &mut handshake)?;
    write_handshake(&mut stream, &mut handshake, local_hello)?;
    let remote_hello: PeerHello = read_handshake(&mut stream, &mut handshake)?;
    finish_handshake(stream, handshake, remote_hello)
}

fn handshake_state(keypair: &StaticKeypair, initiator: bool) -> Result<HandshakeState> {
    let params: NoiseParams = NOISE_PATTERN
        .parse()
        .map_err(|error| AppError::Protocol(format!("parse Noise parameters: {error}")))?;
    let builder = Builder::new(params)
        .local_private_key(keypair.private_bytes())
        .map_err(|error| AppError::Protocol(format!("configure Noise keypair: {error}")))?;
    let state = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    };
    state.map_err(|error| AppError::Protocol(format!("initialize Noise handshake: {error}")))
}

fn write_handshake<S: Write, T: Serialize>(
    stream: &mut S,
    handshake: &mut HandshakeState,
    payload: &T,
) -> Result<()> {
    let payload = serde_json::to_vec(payload)
        .map_err(|error| AppError::Protocol(format!("serialize handshake payload: {error}")))?;
    let mut message = vec![0u8; payload.len() + 128];
    let written = handshake
        .write_message(&payload, &mut message)
        .map_err(|error| AppError::Protocol(format!("write Noise handshake: {error}")))?;
    message.truncate(written);
    write_u16_frame(stream, &message)
}

fn read_handshake<S: Read, T: DeserializeOwned>(
    stream: &mut S,
    handshake: &mut HandshakeState,
) -> Result<T> {
    let message = read_u16_frame(stream)?;
    let mut payload = vec![0u8; message.len()];
    let read = handshake
        .read_message(&message, &mut payload)
        .map_err(|error| AppError::Protocol(format!("read Noise handshake: {error}")))?;
    payload.truncate(read);
    serde_json::from_slice(&payload)
        .map_err(|error| AppError::Protocol(format!("parse handshake payload: {error}")))
}

fn finish_handshake<S>(
    stream: S,
    handshake: HandshakeState,
    remote_hello: PeerHello,
) -> Result<SecureTransport<S>> {
    let remote_public_key: [u8; 32] = handshake
        .get_remote_static()
        .ok_or_else(|| AppError::Protocol("Noise handshake omitted the remote static key".into()))?
        .try_into()
        .map_err(|_| AppError::Protocol("Noise remote static key has invalid length".into()))?;
    let noise = handshake
        .into_transport_mode()
        .map_err(|error| AppError::Protocol(format!("finish Noise handshake: {error}")))?;
    Ok(SecureTransport {
        stream,
        noise,
        remote_hello,
        remote_public_key,
    })
}

fn write_u16_frame(stream: &mut impl Write, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_HANDSHAKE_FRAME {
        return Err(AppError::Protocol(
            "Noise handshake frame is too large".into(),
        ));
    }
    stream
        .write_all(&(payload.len() as u16).to_be_bytes())
        .and_then(|_| stream.write_all(payload))
        .and_then(|_| stream.flush())
        .map_err(|error| AppError::Transport(format!("write peer handshake frame: {error}")))
}

fn read_u16_frame(stream: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0u8; 2];
    stream
        .read_exact(&mut length)
        .map_err(|error| AppError::Transport(format!("read peer handshake length: {error}")))?;
    let mut payload = vec![0u8; u16::from_be_bytes(length) as usize];
    stream
        .read_exact(&mut payload)
        .map_err(|error| AppError::Transport(format!("read peer handshake frame: {error}")))?;
    Ok(payload)
}

fn write_u32_frame(stream: &mut impl Write, payload: &[u8]) -> Result<()> {
    stream
        .write_all(&(payload.len() as u32).to_be_bytes())
        .and_then(|_| stream.write_all(payload))
        .and_then(|_| stream.flush())
        .map_err(|error| AppError::Transport(format!("write encrypted peer frame: {error}")))
}

fn read_u32_frame(stream: &mut impl Read, maximum: usize) -> Result<Vec<u8>> {
    let mut length = [0u8; 4];
    stream
        .read_exact(&mut length)
        .map_err(|error| AppError::Transport(format!("read encrypted peer length: {error}")))?;
    let length = u32::from_be_bytes(length) as usize;
    if length > maximum {
        return Err(AppError::Protocol(format!(
            "encrypted peer frame length {length} exceeds {maximum}"
        )));
    }
    let mut payload = vec![0u8; length];
    stream
        .read_exact(&mut payload)
        .map_err(|error| AppError::Transport(format!("read encrypted peer frame: {error}")))?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;
    use crate::agent::identity::{DisplayIdentity, LogicalBounds, PixelSize};

    fn fingerprint() -> MonitorFingerprint {
        DisplayIdentity {
            display_id: "test".into(),
            manufacturer: "GSM".into(),
            product_code: 0x5bf5,
            model_name: None,
            text_serial: Some("shared".into()),
            numeric_serial: None,
            logical_bounds: LogicalBounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            native_size: PixelSize {
                width: 2560,
                height: 1440,
            },
            online: true,
            active: true,
            built_in: false,
        }
        .normalized_monitor_identity()
        .unwrap()
        .fingerprint
    }

    #[test]
    fn noise_xx_authenticates_both_peers_and_encrypts_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let responder_key = StaticKeypair::generate().unwrap();
        let expected_responder_public = *responder_key.public_bytes();
        let responder_hello = PeerHello::new(Uuid::new_v4(), PlatformKind::Macos, fingerprint());

        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut secure = respond(stream, &responder_key, &responder_hello).unwrap();
            let message = secure.receive().unwrap();
            assert!(matches!(message, AgentMessage::Preview { .. }));
            secure
                .send(&AgentMessage::Prepared {
                    handoff_id: Uuid::nil(),
                })
                .unwrap();
            *secure.remote_public_key()
        });

        let initiator_key = StaticKeypair::generate().unwrap();
        let expected_initiator_public = *initiator_key.public_bytes();
        let initiator_hello = PeerHello::new(Uuid::new_v4(), PlatformKind::Windows, fingerprint());
        let mut secure = initiate(
            TcpStream::connect(address).unwrap(),
            &initiator_key,
            &initiator_hello,
        )
        .unwrap();
        assert_eq!(*secure.remote_public_key(), expected_responder_public);
        secure
            .send(&AgentMessage::Preview {
                handoff_id: Uuid::nil(),
                normalized_x: 0.25,
                direction: HandoffDirection::BottomToTop,
            })
            .unwrap();
        assert!(matches!(
            secure.receive().unwrap(),
            AgentMessage::Prepared { .. }
        ));
        assert_eq!(worker.join().unwrap(), expected_initiator_public);
    }

    #[test]
    fn changed_peer_key_is_rejected() {
        let saved_key = StaticKeypair::generate().unwrap();
        let changed_key = StaticKeypair::generate().unwrap();
        let instance_id = Uuid::new_v4();
        let saved = PeerTrust {
            instance_id,
            public_key: saved_key.public_key_string(),
        };
        assert!(verify_peer_trust(instance_id, changed_key.public_bytes(), Some(&saved)).is_err());
    }
}
