// SPDX-License-Identifier: GPL-3.0-only

use std::{net::TcpStream, time::Duration};

use serde::{Deserialize, Serialize};
use snow::Builder;

use crate::{
    error::{AppError, Result},
    secure_channel::{Channel, read_u16_frame, write_u16_frame},
};

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
pub(super) const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CursorUpdate {
    pub(super) height: Option<f64>,
}

pub(super) fn authenticate(
    mut stream: TcpStream,
    key: &[u8; 32],
    initiator: bool,
) -> Result<Channel<TcpStream>> {
    // macOS inherits O_NONBLOCK from the listener. The framing code uses blocking
    // reads with a deadline, so normalize the connected socket before the handshake.
    stream
        .set_nonblocking(false)
        .and_then(|_| stream.set_nodelay(true))
        .and_then(|_| stream.set_read_timeout(Some(TIMEOUT)))
        .and_then(|_| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|error| AppError::Transport(format!("configure edge connection: {error}")))?;
    let builder = Builder::new(PATTERN.parse().map_err(noise_error)?)
        .psk(0, key)
        .and_then(|builder| builder.prologue(b"monitor-kvm/cursor-sync/v1"))
        .map_err(noise_error)?;
    let mut handshake = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(noise_error)?;
    let mut output = [0; 128];
    for write in [initiator, !initiator] {
        if write {
            let bytes = handshake
                .write_message(&[], &mut output)
                .map_err(noise_error)?;
            write_u16_frame(&mut stream, &output[..bytes])?;
        } else {
            let frame = read_u16_frame(&mut stream)?;
            if handshake
                .read_message(&frame, &mut output)
                .map_err(noise_error)?
                != 0
            {
                return Err(AppError::Protocol(
                    "unexpected edge handshake payload".into(),
                ));
            }
        }
    }
    let transport = handshake.into_transport_mode().map_err(noise_error)?;
    Ok(Channel::new(stream, transport))
}

fn noise_error(error: snow::Error) -> AppError {
    AppError::Protocol(format!("authenticate edge peer: {error}"))
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use super::*;

    #[test]
    fn authenticated_channel_carries_cursor_updates_in_both_directions() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let key = [7; 32];
        let mac = thread::spawn(move || {
            let mut peer = authenticate(listener.accept().unwrap().0, &key, false).unwrap();
            assert_eq!(peer.receive::<CursorUpdate>().unwrap().height, Some(0.25));
            peer.send(&CursorUpdate { height: Some(0.5) }).unwrap();
        });
        let mut peer = authenticate(TcpStream::connect(addr).unwrap(), &key, true).unwrap();
        peer.send(&CursorUpdate { height: Some(0.25) }).unwrap();
        assert_eq!(peer.receive::<CursorUpdate>().unwrap().height, Some(0.5));
        mac.join().unwrap();
    }

    #[test]
    fn accepted_nonblocking_socket_waits_for_handshake_and_encrypted_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        // Darwin inherits this flag from the listener. Exercise it on every test host.
        accepted.set_nonblocking(true).unwrap();
        let key = [7; 32];
        let mac = thread::spawn(move || -> Result<()> {
            let mut peer = authenticate(accepted, &key, false)?;
            for _ in 0..3 {
                assert_eq!(peer.receive::<CursorUpdate>()?.height, None);
                peer.send(&CursorUpdate { height: None })?;
            }
            Ok(())
        });
        let windows = thread::spawn(move || -> Result<()> {
            thread::sleep(Duration::from_millis(40));
            let mut peer = authenticate(client, &key, true)?;
            for _ in 0..3 {
                thread::sleep(Duration::from_millis(20));
                peer.send(&CursorUpdate { height: None })?;
                assert_eq!(peer.receive::<CursorUpdate>()?.height, None);
            }
            Ok(())
        });
        mac.join().unwrap().unwrap();
        windows.join().unwrap().unwrap();
    }

    #[test]
    fn wrong_key_is_rejected_before_application_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mac = thread::spawn(move || {
            assert!(authenticate(listener.accept().unwrap().0, &[7; 32], false).is_err());
        });
        assert!(authenticate(TcpStream::connect(addr).unwrap(), &[8; 32], true).is_err());
        mac.join().unwrap();
    }
}
