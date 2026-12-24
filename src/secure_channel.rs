// SPDX-License-Identifier: GPL-3.0-only

use std::io::{Read, Write};

use serde::{Serialize, de::DeserializeOwned};
use snow::TransportState;

use crate::error::{AppError, Result};

const MAX_HANDSHAKE_FRAME: usize = u16::MAX as usize;
const MAX_PLAINTEXT: usize = 60 * 1024;

pub(crate) struct Channel<S> {
    stream: S,
    noise: TransportState,
}

impl<S> Channel<S> {
    pub(crate) fn new(stream: S, noise: TransportState) -> Self {
        Self { stream, noise }
    }
}

impl<S: Read + Write> Channel<S> {
    pub(crate) fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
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

    pub(crate) fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let ciphertext = read_transport_frame(&mut self.stream)?;
        self.decode(&ciphertext)
    }

    pub(crate) fn stream(&self) -> &S {
        &self.stream
    }

    pub(crate) fn decode<T: DeserializeOwned>(&mut self, ciphertext: &[u8]) -> Result<T> {
        let mut plaintext = vec![0u8; ciphertext.len()];
        let read = self
            .noise
            .read_message(ciphertext, &mut plaintext)
            .map_err(|error| AppError::Protocol(format!("decrypt peer message: {error}")))?;
        plaintext.truncate(read);
        serde_json::from_slice(&plaintext)
            .map_err(|error| AppError::Protocol(format!("parse peer message: {error}")))
    }
}

pub(crate) fn write_u16_frame(stream: &mut impl Write, payload: &[u8]) -> Result<()> {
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

pub(crate) fn read_u16_frame(stream: &mut impl Read) -> Result<Vec<u8>> {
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
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    stream
        .write_all(&frame)
        .and_then(|_| stream.flush())
        .map_err(|error| AppError::Transport(format!("write encrypted peer frame: {error}")))
}

pub(crate) fn read_transport_frame(stream: &mut impl Read) -> Result<Vec<u8>> {
    let maximum = MAX_PLAINTEXT + 16;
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
