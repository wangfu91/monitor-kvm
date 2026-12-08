// SPDX-License-Identifier: GPL-3.0-only

use std::{
    fs,
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

use super::wire::{CursorUpdate, authenticate};
use crate::error::{AppError, Result};

const UPDATE_LIFETIME: Duration = Duration::from_millis(750);
const NETWORK_TICK: Duration = Duration::from_millis(25);
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
type Placement = (Instant, f64);

pub(super) enum Endpoint {
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    Listen(SocketAddr),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Connect(SocketAddr),
}

enum Connection {
    Listener(TcpListener),
    Client(SocketAddr),
}

impl Connection {
    fn open(endpoint: Endpoint) -> Result<Self> {
        match endpoint {
            Endpoint::Listen(address) => {
                let listener = TcpListener::bind(address).map_err(|error| {
                    AppError::Transport(format!("listen for cursor sync at {address}: {error}"))
                })?;
                Ok(Self::Listener(listener))
            }
            Endpoint::Connect(address) => Ok(Self::Client(address)),
        }
    }

    fn stream(&self) -> std::io::Result<TcpStream> {
        match self {
            Self::Listener(listener) => listener.accept().map(|(stream, _)| stream),
            Self::Client(address) => TcpStream::connect_timeout(address, Duration::from_secs(2)),
        }
    }
}

pub(super) struct CursorSync {
    outgoing: SyncSender<Placement>,
    incoming: Receiver<Placement>,
}

impl CursorSync {
    pub(super) fn start(endpoint: Endpoint, key_file: &Path) -> Result<Self> {
        let text = fs::read_to_string(key_file).map_err(|error| {
            AppError::ConfigInvalid(format!("read cursor sync key file: {error}"))
        })?;
        let mut key = [0; 32];
        hex::decode_to_slice(text.trim_start_matches('\u{feff}').trim(), &mut key).map_err(
            |_| {
                AppError::ConfigInvalid(
                    "cursor sync key must contain 64 hexadecimal characters".into(),
                )
            },
        )?;
        let connection = Connection::open(endpoint)?;
        let (outgoing, to_peer) = mpsc::sync_channel(1);
        let (from_peer, incoming) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("monitor-kvm-cursor-sync".into())
            .spawn(move || run(connection, &key, to_peer, from_peer))
            .map_err(|error| AppError::Transport(format!("start cursor sync: {error}")))?;
        Ok(Self { outgoing, incoming })
    }

    pub(super) fn send(&self, height: f64) {
        let _ = self.outgoing.try_send((Instant::now(), height));
    }

    pub(super) fn receive(&self) -> Option<f64> {
        fresh(&self.incoming)
    }
}

fn run(
    connection: Connection,
    key: &[u8; 32],
    outgoing: Receiver<Placement>,
    incoming: SyncSender<Placement>,
) {
    let initiator = matches!(connection, Connection::Client(_));
    let mut last_error = String::new();
    loop {
        let result: Result<()> = connection
            .stream()
            .map_err(|error| AppError::Transport(format!("connect cursor sync: {error}")))
            .and_then(|stream| authenticate(stream, key, initiator))
            .and_then(|mut peer| {
                println!("Cursor sync connected");
                last_error.clear();
                loop {
                    let height = fresh(&outgoing);
                    peer.send(&CursorUpdate { height })?;
                    if let Some(height) = peer.receive::<CursorUpdate>()?.height
                        && (0.0..=1.0).contains(&height)
                    {
                        let _ = incoming.try_send((Instant::now(), height));
                    }
                    thread::sleep(NETWORK_TICK);
                }
            });
        if let Err(error) = result {
            let message = error.to_string();
            if message != last_error {
                eprintln!("Cursor sync unavailable: {message}");
                last_error = message;
            }
        }
        thread::sleep(RECONNECT_DELAY);
    }
}

fn fresh(receiver: &Receiver<Placement>) -> Option<f64> {
    let (created, height) = receiver.try_recv().ok()?;
    (created.elapsed() <= UPDATE_LIFETIME).then_some(height)
}
