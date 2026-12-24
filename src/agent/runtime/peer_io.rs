// SPDX-License-Identifier: GPL-3.0-only

use crate::{
    agent::{
        diagnostics::event,
        noise::{AgentMessage, SecureTransport},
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

// Read complete frames without holding the Noise session lock. Only the short
// encrypt/write and decrypt operations serialize; an idle peer never blocks a push.
pub(super) struct PeerIo {
    pub(super) send: mpsc::SyncSender<AgentMessage>,
    pub(super) replies: Receiver<Result<AgentMessage>>,
    socket: TcpStream,
}
impl Drop for PeerIo {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}
impl PeerIo {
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
