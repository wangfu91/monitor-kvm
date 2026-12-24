// SPDX-License-Identifier: GPL-3.0-only

use std::io::{Read, Write};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, params::NoiseParams};
use uuid::Uuid;

use crate::{
    error::{AppError, Result},
    secure_channel::{Channel, read_u16_frame, write_u16_frame},
};

use super::{
    PlatformKind,
    key_store::PeerTrust,
    pairing::{AGENT_PROTOCOL_VERSION, DUALUP_PROFILE_ID},
    settings::PicturePosition,
};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_SHA256";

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
}

impl PeerHello {
    pub fn new(instance_id: Uuid, platform: PlatformKind) -> Self {
        Self {
            protocol_version: AGENT_PROTOCOL_VERSION,
            instance_id,
            platform,
            profile_id: DUALUP_PROFILE_ID.into(),
        }
    }

    pub fn validate_for(&self, local_platform: PlatformKind) -> Result<()> {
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
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffDirection {
    TopToBottom,
    BottomToTop,
    LeftToRight,
    RightToLeft,
}

impl HandoffDirection {
    pub const fn from_source(position: PicturePosition) -> Self {
        match position {
            PicturePosition::Left => Self::LeftToRight,
            PicturePosition::Right => Self::RightToLeft,
            PicturePosition::Top => Self::TopToBottom,
            PicturePosition::Bottom => Self::BottomToTop,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SwitchReadiness {
    Unavailable,
    DesktopUnavailable,
    DisplayUnavailable,
    ManualOnly,
    ManualAndEdge,
}

impl SwitchReadiness {
    pub fn allows_manual(self) -> bool {
        self != Self::Unavailable
    }

    pub fn new(available: bool, edge_paused: bool) -> Self {
        match (available, edge_paused) {
            (false, _) => Self::Unavailable,
            (true, true) => Self::ManualOnly,
            (true, false) => Self::ManualAndEdge,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AgentMessage {
    Heartbeat {
        ready: SwitchReadiness,
        position: Option<PicturePosition>,
        revision: (u64, u8),
        modifier: super::settings::HandoffModifier,
        sequence: u64,
    },
    Preview {
        handoff_id: Uuid,
        #[serde(rename = "normalized_x")]
        edge_fraction: f64,
        direction: HandoffDirection,
    },
    CancelPreview {
        handoff_id: Uuid,
    },
    PrepareHandoff {
        handoff_id: Uuid,
        #[serde(rename = "normalized_x")]
        edge_fraction: f64,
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
    channel: Channel<S>,
    remote_hello: PeerHello,
    remote_public_key: [u8; 32],
    transcript: Vec<u8>,
}

impl SecureTransport<std::net::TcpStream> {
    pub(super) fn socket(&self) -> &std::net::TcpStream {
        self.channel.stream()
    }
    pub(super) fn decode(&mut self, frame: &[u8]) -> Result<AgentMessage> {
        self.channel.decode(frame)
    }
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
    /// Authenticate this specific Noise session before allowing either side to pin a key.
    pub fn confirm_pin(&mut self, pin: &str, windows: bool) -> Result<()> {
        use spake2::{Ed25519Group, Identity, Password, Spake2};
        let password = Password::new(pin.as_bytes());
        let windows_id = Identity::new(b"monitor-kvm/windows/v2");
        let mac_id = Identity::new(&self.transcript);
        let (exchange, share) = if windows {
            Spake2::<Ed25519Group>::start_a(&password, &windows_id, &mac_id)
        } else {
            Spake2::<Ed25519Group>::start_b(&password, &windows_id, &mac_id)
        };
        self.channel.send(&share)?;
        let remote: Vec<u8> = self.channel.receive()?;
        let secret = exchange
            .finish(&remote)
            .map_err(|_| AppError::Protocol("Invalid PIN exchange".into()))?;
        let proof = |role: bool| -> [u8; 32] {
            Sha256::new()
                .chain_update(b"monitor-kvm/pin-confirm/v2")
                .chain_update(&secret)
                .chain_update(&self.transcript)
                .chain_update([role as u8])
                .finalize()
                .into()
        };
        self.channel.send(&proof(windows))?;
        let remote: [u8; 32] = self.channel.receive()?;
        if proof(!windows) != remote {
            return Err(AppError::Protocol(
                "PIN did not match. Request a new PIN.".into(),
            ));
        }
        Ok(())
    }

    pub fn send(&mut self, message: &AgentMessage) -> Result<()> {
        self.channel.send(message)
    }

    pub fn receive(&mut self) -> Result<AgentMessage> {
        self.channel.receive()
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
    let transcript = handshake.get_handshake_hash().to_vec();
    let noise = handshake
        .into_transport_mode()
        .map_err(|error| AppError::Protocol(format!("finish Noise handshake: {error}")))?;
    Ok(SecureTransport {
        transcript,
        channel: Channel::new(stream, noise),
        remote_hello,
        remote_public_key,
    })
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;
    #[test]
    fn edge_fraction_keeps_the_original_wire_field() {
        for kind in ["preview", "prepare-handoff"] {
            let legacy = serde_json::json!({"type":kind, "handoff_id":Uuid::nil(), "normalized_x":0.25, "direction":"bottom-to-top"});
            let message: AgentMessage = serde_json::from_value(legacy.clone()).unwrap();
            assert_eq!(serde_json::to_value(message).unwrap(), legacy);
        }
    }

    #[test]
    fn noise_xx_authenticates_both_peers_and_encrypts_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let responder_key = StaticKeypair::generate().unwrap();
        let expected_responder_public = *responder_key.public_bytes();
        let responder_hello = PeerHello::new(Uuid::new_v4(), PlatformKind::Macos);

        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut secure = respond(stream, &responder_key, &responder_hello).unwrap();
            secure.confirm_pin("000123", false).unwrap();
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
        let initiator_hello = PeerHello::new(Uuid::new_v4(), PlatformKind::Windows);
        let mut secure = initiate(
            TcpStream::connect(address).unwrap(),
            &initiator_key,
            &initiator_hello,
        )
        .unwrap();
        secure.confirm_pin("000123", true).unwrap();
        assert_eq!(*secure.remote_public_key(), expected_responder_public);
        secure
            .send(&AgentMessage::Preview {
                handoff_id: Uuid::nil(),
                edge_fraction: 0.25,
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
    fn mismatched_pins_fail_on_both_ends() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let key = StaticKeypair::generate().unwrap();
            respond(
                listener.accept().unwrap().0,
                &key,
                &PeerHello::new(key.instance_id(), PlatformKind::Macos),
            )
            .unwrap()
            .confirm_pin("000111", false)
            .is_err()
        });
        let key = StaticKeypair::generate().unwrap();
        let mut session = initiate(
            TcpStream::connect(addr).unwrap(),
            &key,
            &PeerHello::new(key.instance_id(), PlatformKind::Windows),
        )
        .unwrap();
        assert!(session.confirm_pin("000112", true).is_err());
        assert!(worker.join().unwrap());
    }

    #[test]
    fn paused_peer_advertises_manual_switching_only() {
        for (available, paused, expected) in [
            (true, true, SwitchReadiness::ManualOnly),
            (true, false, SwitchReadiness::ManualAndEdge),
            (false, true, SwitchReadiness::Unavailable),
            (false, false, SwitchReadiness::Unavailable),
        ] {
            let heartbeat = AgentMessage::Heartbeat {
                ready: SwitchReadiness::new(available, paused),
                position: None,
                revision: (0, 0),
                modifier: super::super::settings::HandoffModifier::Control,
                sequence: 1,
            };
            let wire = serde_json::to_vec(&heartbeat).unwrap();
            let AgentMessage::Heartbeat { ready, .. } = serde_json::from_slice(&wire).unwrap()
            else {
                panic!("expected heartbeat")
            };
            assert_eq!(ready, expected);
            assert_eq!(ready.allows_manual(), available);
        }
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
