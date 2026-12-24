// SPDX-License-Identifier: GPL-3.0-only

use crate::{
    agent::{
        diagnostics::event,
        noise::{AgentMessage, SecureTransport, SwitchReadiness},
    },
    error::Result,
};
use std::{
    net::TcpStream,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread,
    time::Instant,
};

// V3 rejects unknown fields in both Hello and Heartbeat, but treats sequence
// as an opaque u64. Advertise support in its top bit and only send extended
// readiness after seeing the same bit on this authenticated connection.
const EXTENDED_READINESS: u64 = 1 << 63;

#[derive(Default)]
struct PeerFeatures {
    extended_readiness: bool,
}

impl PeerFeatures {
    fn observe(&mut self, message: &AgentMessage) {
        if let AgentMessage::Heartbeat { sequence, .. } = message {
            self.extended_readiness = sequence & EXTENDED_READINESS != 0;
        }
    }

    fn encode(&self, message: &mut AgentMessage) {
        if let AgentMessage::Heartbeat {
            sequence, ready, ..
        } = message
        {
            *sequence |= EXTENDED_READINESS;
            if !self.extended_readiness
                && matches!(
                    ready,
                    SwitchReadiness::DesktopUnavailable | SwitchReadiness::DisplayUnavailable
                )
            {
                *ready = SwitchReadiness::ManualOnly;
            }
        }
    }
}

// Read complete frames without holding the Noise session lock. Only the short
// encrypt/write and decrypt operations serialize; an idle peer never blocks a push.
pub(super) struct PeerIo {
    features: PeerFeatures,
    send: mpsc::SyncSender<AgentMessage>,
    replies: Receiver<Result<AgentMessage>>,
    socket: TcpStream,
}
impl Drop for PeerIo {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}
impl PeerIo {
    pub(super) fn receive(
        &mut self,
    ) -> std::result::Result<Result<AgentMessage>, mpsc::TryRecvError> {
        let reply = self.replies.try_recv()?;
        if let Ok(message) = &reply {
            self.features.observe(message);
        }
        Ok(reply)
    }

    pub(super) fn enqueue(&self, mut message: AgentMessage) -> Result<()> {
        self.features.encode(&mut message);
        self.send
            .try_send(message)
            .map_err(|_| crate::error::AppError::Transport("peer writer unavailable".into()))
    }

    pub(super) fn start(transport: SecureTransport<TcpStream>) -> Result<Self> {
        let socket = transport.socket().try_clone().map_err(socket_error)?;
        socket.set_nodelay(true).map_err(socket_error)?;
        let mut reader = socket.try_clone().map_err(socket_error)?;
        let session = Arc::new(Mutex::new(transport));
        let writer = session.clone();
        let (send, requests) = mpsc::sync_channel::<AgentMessage>(16);
        let (responses, replies) = mpsc::sync_channel(16);
        let agent = thread::current();
        thread::spawn(move || {
            for msg in requests {
                let start = Instant::now();
                let mut transport = writer.lock().unwrap_or_else(|e| e.into_inner());
                if transport.send(&msg).is_err() {
                    let _ = transport.socket().shutdown(std::net::Shutdown::Both);
                    break;
                }
                drop(transport);
                match msg {
                    AgentMessage::PrepareHandoff { handoff_id, .. } => event(format_args!(
                        "perf id={handoff_id} prepare_send_us={}",
                        start.elapsed().as_micros()
                    )),
                    AgentMessage::Prepared { handoff_id } => event(format_args!(
                        "perf id={handoff_id} ack_send_us={}",
                        start.elapsed().as_micros()
                    )),
                    _ => {}
                }
            }
        });
        thread::spawn(move || {
            loop {
                let result =
                    crate::secure_channel::read_transport_frame(&mut reader).and_then(|frame| {
                        session
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .decode(&frame)
                    });
                let failed = result.is_err();
                if responses.send(result).is_err() {
                    break;
                }
                agent.unpark();
                if failed {
                    break;
                }
            }
        });
        Ok(Self {
            features: PeerFeatures::default(),
            send,
            replies,
            socket,
        })
    }
}

fn socket_error(e: std::io::Error) -> crate::error::AppError {
    crate::error::AppError::Transport(format!("configure peer stream: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::PEER_HEALTH_TIMEOUT;
    use super::*;
    use crate::agent::{
        PlatformKind,
        noise::{PeerHello, StaticKeypair, initiate, respond},
    };
    use std::net::TcpListener;
    use uuid::Uuid;
    fn heartbeat(ready: SwitchReadiness) -> AgentMessage {
        AgentMessage::Heartbeat {
            ready,
            position: None,
            revision: (1, 0),
            modifier: crate::agent::settings::HandoffModifier::None,
            sequence: 42,
        }
    }

    #[test]
    fn legacy_v3_can_decode_every_readiness_before_negotiation() {
        use SwitchReadiness::*;
        #[derive(serde::Deserialize)]
        #[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
        enum LegacyMessage {
            Heartbeat {
                ready: LegacyReady,
                position: Option<crate::agent::settings::PicturePosition>,
                revision: (u64, u8),
                modifier: crate::agent::settings::HandoffModifier,
                sequence: u64,
            },
        }
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(rename_all = "kebab-case")]
        enum LegacyReady {
            Unavailable,
            ManualOnly,
            ManualAndEdge,
        }

        let mut peer = PeerFeatures::default();
        for (state, expected) in [
            (DesktopUnavailable, LegacyReady::ManualOnly),
            (DisplayUnavailable, LegacyReady::ManualOnly),
            (ManualOnly, LegacyReady::ManualOnly),
            (ManualAndEdge, LegacyReady::ManualAndEdge),
            (Unavailable, LegacyReady::Unavailable),
        ] {
            let mut message = heartbeat(state);
            peer.encode(&mut message);
            let LegacyMessage::Heartbeat {
                ready,
                position,
                revision,
                modifier,
                sequence,
            } = serde_json::from_slice(&serde_json::to_vec(&message).unwrap()).unwrap();
            assert_eq!(ready, expected);
            assert_eq!(
                (position, revision, modifier, sequence),
                (
                    None,
                    (1, 0),
                    crate::agent::settings::HandoffModifier::None,
                    EXTENDED_READINESS | 42
                )
            );
            peer.observe(&heartbeat(ManualAndEdge));
        }
    }

    #[test]
    fn extended_readiness_requires_a_signal_on_each_connection() {
        use SwitchReadiness::*;
        for state in [DesktopUnavailable, DisplayUnavailable] {
            let mut incoming = heartbeat(ManualAndEdge);
            PeerFeatures::default().encode(&mut incoming);
            let mut peer = PeerFeatures::default();
            peer.observe(&incoming);
            let mut message = heartbeat(state);
            peer.encode(&mut message);
            assert!(matches!(message,AgentMessage::Heartbeat{ready,..} if ready==state));
            let mut next = heartbeat(state);
            PeerFeatures::default().encode(&mut next);
            assert!(matches!(
                next,
                AgentMessage::Heartbeat {
                    ready: ManualOnly,
                    ..
                }
            ));
        }
    }

    #[test]
    fn peer_can_push_before_first_local_send_and_receive_a_burst() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let msg = AgentMessage::Prepared {
            handoff_id: Uuid::nil(),
        };
        let remote = msg.clone();
        let mac = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(PEER_HEALTH_TIMEOUT)).unwrap();
            let key = StaticKeypair::generate().unwrap();
            let io = PeerIo::start(
                respond(
                    stream,
                    &key,
                    &PeerHello::new(key.instance_id(), PlatformKind::Macos),
                )
                .unwrap(),
            )
            .unwrap();
            io.send.send(remote.clone()).unwrap();
            for _ in 0..3 {
                assert_eq!(
                    io.replies
                        .recv_timeout(PEER_HEALTH_TIMEOUT)
                        .unwrap()
                        .unwrap(),
                    remote
                );
            }
            io.send.send(remote).unwrap();
            assert!(
                io.replies
                    .recv_timeout(PEER_HEALTH_TIMEOUT)
                    .unwrap()
                    .is_err()
            );
        });
        let key = StaticKeypair::generate().unwrap();
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(PEER_HEALTH_TIMEOUT)).unwrap();
        let io = PeerIo::start(
            initiate(
                stream,
                &key,
                &PeerHello::new(key.instance_id(), PlatformKind::Windows),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(io.socket.nodelay().unwrap());
        assert_eq!(
            io.replies
                .recv_timeout(PEER_HEALTH_TIMEOUT)
                .unwrap()
                .unwrap(),
            msg
        );
        for _ in 0..3 {
            io.send.send(msg.clone()).unwrap();
        }
        // Sending only enqueues work. Wait for the peer to acknowledge the
        // entire burst before dropping the socket.
        assert_eq!(
            io.replies
                .recv_timeout(PEER_HEALTH_TIMEOUT)
                .unwrap()
                .unwrap(),
            msg
        );
        drop(io);
        mac.join().unwrap();
    }

    #[test]
    fn peer_worker_exchanges_ordered_messages_and_reports_disconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mac = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(PEER_HEALTH_TIMEOUT)).unwrap();
            let key = StaticKeypair::generate().unwrap();
            let mut transport = respond(
                stream,
                &key,
                &PeerHello::new(key.instance_id(), PlatformKind::Macos),
            )
            .unwrap();
            for _ in 0..3 {
                let msg = transport.receive().unwrap();
                transport.send(&msg).unwrap();
            }
        });
        let key = StaticKeypair::generate().unwrap();
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(PEER_HEALTH_TIMEOUT)).unwrap();
        let io = PeerIo::start(
            initiate(
                stream,
                &key,
                &PeerHello::new(key.instance_id(), PlatformKind::Windows),
            )
            .unwrap(),
        )
        .unwrap();
        for _ in 0..3 {
            let msg = AgentMessage::Prepared {
                handoff_id: Uuid::new_v4(),
            };
            io.send.send(msg.clone()).unwrap();
            assert_eq!(
                io.replies
                    .recv_timeout(PEER_HEALTH_TIMEOUT)
                    .unwrap()
                    .unwrap(),
                msg
            );
        }
        mac.join().unwrap();
        assert!(
            io.replies
                .recv_timeout(PEER_HEALTH_TIMEOUT)
                .unwrap()
                .is_err()
        );
    }
}
