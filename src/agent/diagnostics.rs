// SPDX-License-Identifier: GPL-3.0-only
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{OnceLock, mpsc},
    time::SystemTime,
};

const LIMIT: u64 = 1024 * 1024;
static LOG: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();

pub(super) fn start(config: &Path) {
    let path = config.with_file_name("handoff.log");
    LOG.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<String>(128);
        std::thread::spawn(move || {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            for line in rx {
                let _ = append(&path, &line, LIMIT);
            }
        });
        tx
    });
}
pub(super) fn event(message: impl std::fmt::Display) {
    if let Some(tx) = LOG.get() {
        let ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let _ = tx.try_send(format!("{ms} {message}\n"));
    }
}
fn append(path: &Path, line: &str, limit: u64) -> io::Result<()> {
    if path
        .metadata()
        .is_ok_and(|m| m.len() + line.len() as u64 > limit)
    {
        let previous = path.with_extension("log.1");
        if previous.exists() {
            fs::remove_file(&previous)?;
        }
        fs::rename(path, previous)?;
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}
#[test]
fn rotation_keeps_one_previous_file() {
    let path = std::env::temp_dir().join(format!("{}.log", uuid::Uuid::new_v4()));
    for s in ["first", "second", "third"] {
        append(&path, s, 6).unwrap();
    }
    let prev = path.with_extension("log.1");
    assert_eq!(fs::read_to_string(&prev).unwrap(), "second");
    assert_eq!(fs::read_to_string(&path).unwrap(), "third");
    fs::remove_file(prev).unwrap();
    fs::remove_file(path).unwrap();
}
