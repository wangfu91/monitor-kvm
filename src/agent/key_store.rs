// SPDX-License-Identifier: GPL-3.0-only

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::noise::StaticKeypair;

const KEY_BYTES: usize = 32;
const RECORD_MAGIC: &[u8; 4] = b"MKK1";
const RECORD_LEN: usize = RECORD_MAGIC.len() + KEY_BYTES * 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerTrust {
    pub instance_id: Uuid,
    pub public_key: String,
}

pub fn load_or_create() -> Result<StaticKeypair> {
    platform::load_or_create()
}

pub fn load_peer_trust() -> Result<Option<PeerTrust>> {
    platform::load_peer_trust()
}

pub fn save_peer_trust(trust: &PeerTrust) -> Result<()> {
    platform::save_peer_trust(trust)
}

pub fn reset_peer_trust() -> Result<()> {
    platform::reset_peer_trust()
}

fn encode_trust(trust: &PeerTrust) -> Result<Vec<u8>> {
    serde_json::to_vec(trust)
        .map_err(|error| AppError::ConfigInvalid(format!("serialize peer trust: {error}")))
}

fn decode_trust(record: &[u8]) -> Result<PeerTrust> {
    serde_json::from_slice(record)
        .map_err(|error| AppError::ConfigInvalid(format!("parse protected peer trust: {error}")))
}

fn encode(keypair: &StaticKeypair) -> [u8; RECORD_LEN] {
    let mut record = [0_u8; RECORD_LEN];
    record[..RECORD_MAGIC.len()].copy_from_slice(RECORD_MAGIC);
    record[RECORD_MAGIC.len()..RECORD_MAGIC.len() + KEY_BYTES]
        .copy_from_slice(keypair.private_bytes());
    record[RECORD_MAGIC.len() + KEY_BYTES..].copy_from_slice(keypair.public_bytes());
    record
}

fn decode(record: &[u8]) -> Result<StaticKeypair> {
    if record.len() != RECORD_LEN || &record[..RECORD_MAGIC.len()] != RECORD_MAGIC {
        return Err(AppError::ConfigInvalid(
            "the stored agent identity has an unsupported or corrupted format".into(),
        ));
    }
    StaticKeypair::from_private_and_public(
        &record[RECORD_MAGIC.len()..RECORD_MAGIC.len() + KEY_BYTES],
        &record[RECORD_MAGIC.len() + KEY_BYTES..],
    )
}

#[cfg(target_os = "windows")]
mod platform {
    use std::{
        fs,
        path::{Path, PathBuf},
        ptr,
    };

    use directories::ProjectDirs;
    use windows_sys::Win32::{
        Foundation::{GetLastError, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    use super::*;

    const IDENTITY_FILE: &str = "agent-identity.dpapi";
    const TRUST_FILE: &str = "peer-trust-pin-v2.dpapi";

    pub(super) fn load_or_create() -> Result<StaticKeypair> {
        let path = protected_path(IDENTITY_FILE)?;
        if path.exists() {
            let protected = fs::read(&path).map_err(|error| {
                AppError::ConfigInvalid(format!(
                    "could not read protected agent identity {}: {error}",
                    path.display()
                ))
            })?;
            return decode(&unprotect(&protected)?);
        }

        let keypair = StaticKeypair::generate()?;
        let record = encode(&keypair);
        let protected = protect(&record)?;
        write_new_identity(&path, &protected)?;
        Ok(keypair)
    }

    pub(super) fn load_peer_trust() -> Result<Option<PeerTrust>> {
        let path = protected_path(TRUST_FILE)?;
        if !path.exists() {
            return Ok(None);
        }
        let protected = fs::read(&path).map_err(|error| {
            AppError::ConfigInvalid(format!(
                "could not read protected peer trust {}: {error}",
                path.display()
            ))
        })?;
        decode_trust(&unprotect(&protected)?).map(Some)
    }

    pub(super) fn save_peer_trust(trust: &PeerTrust) -> Result<()> {
        if let Some(saved) = load_peer_trust()? {
            if &saved == trust {
                return Ok(());
            }
            return Err(AppError::Protocol(
                "protected peer trust already exists and may not be silently replaced".into(),
            ));
        }
        let record = encode_trust(trust)?;
        let protected = protect(&record)?;
        write_new_identity(&protected_path(TRUST_FILE)?, &protected)
    }

    pub(super) fn reset_peer_trust() -> Result<()> {
        let path = protected_path(TRUST_FILE)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::PermissionDenied(format!(
                "could not remove protected peer trust {}: {error}",
                path.display()
            ))),
        }
    }

    fn protected_path(file_name: &str) -> Result<PathBuf> {
        let dirs = ProjectDirs::from("", "", "monitor-kvm").ok_or_else(|| {
            AppError::ConfigInvalid("could not determine the platform data directory".into())
        })?;
        Ok(dirs.data_local_dir().join(file_name))
    }

    fn write_new_identity(path: &Path, protected: &[u8]) -> Result<()> {
        let parent = path.parent().ok_or_else(|| {
            AppError::ConfigInvalid("agent identity path has no parent directory".into())
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            AppError::ConfigInvalid(format!(
                "could not create agent identity directory {}: {error}",
                parent.display()
            ))
        })?;

        let temporary = path.with_extension("dpapi.new");
        fs::write(&temporary, protected).map_err(|error| {
            AppError::ConfigInvalid(format!(
                "could not write protected agent identity {}: {error}",
                temporary.display()
            ))
        })?;
        fs::rename(&temporary, path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            AppError::ConfigInvalid(format!(
                "could not install protected agent identity {}: {error}",
                path.display()
            ))
        })
    }

    fn protect(plaintext: &[u8]) -> Result<Vec<u8>> {
        crypt(plaintext, true)
    }

    fn unprotect(ciphertext: &[u8]) -> Result<Vec<u8>> {
        crypt(ciphertext, false)
    }

    fn crypt(input: &[u8], protect: bool) -> Result<Vec<u8>> {
        let input_len = u32::try_from(input.len()).map_err(|_| {
            AppError::ConfigInvalid("agent identity record is unexpectedly large".into())
        })?;
        let input_blob = CRYPT_INTEGER_BLOB {
            cbData: input_len,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();

        let succeeded = unsafe {
            if protect {
                CryptProtectData(
                    &input_blob,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input_blob,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if succeeded == 0 {
            let code = unsafe { GetLastError() };
            return Err(AppError::PermissionDenied(format!(
                "Windows could not {} the agent identity with DPAPI (error {code})",
                if protect { "protect" } else { "unprotect" }
            )));
        }

        let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
        let result = bytes.to_vec();
        unsafe {
            LocalFree(output.pbData.cast());
        }
        Ok(result)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dpapi_round_trip_is_current_user_scoped() {
            let plaintext = b"monitor-kvm test identity";
            let ciphertext = protect(plaintext).expect("protect");
            assert_ne!(ciphertext, plaintext);
            assert_eq!(unprotect(&ciphertext).expect("unprotect"), plaintext);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::passwords::{get_generic_password, set_generic_password};

    use super::*;

    const KEYCHAIN_SERVICE: &str = "dev.monitor-kvm.agent-identity";
    const KEYCHAIN_ACCOUNT: &str = "noise-static-key-v1";
    const KEYCHAIN_TRUST_ACCOUNT: &str = "peer-trust-pin-v2";
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25_300;

    pub(super) fn load_or_create() -> Result<StaticKeypair> {
        match get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
            Ok(record) => decode(&record),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => create(),
            Err(error) => Err(AppError::PermissionDenied(format!(
                "macOS Keychain could not read the agent identity: {error}"
            ))),
        }
    }

    fn create() -> Result<StaticKeypair> {
        let keypair = StaticKeypair::generate()?;
        set_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, &encode(&keypair)).map_err(
            |error| {
                AppError::PermissionDenied(format!(
                    "macOS Keychain could not save the agent identity: {error}"
                ))
            },
        )?;
        Ok(keypair)
    }

    pub(super) fn load_peer_trust() -> Result<Option<PeerTrust>> {
        match get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_TRUST_ACCOUNT) {
            Ok(record) => decode_trust(&record).map(Some),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(AppError::PermissionDenied(format!(
                "macOS Keychain could not read peer trust: {error}"
            ))),
        }
    }

    pub(super) fn save_peer_trust(trust: &PeerTrust) -> Result<()> {
        if let Some(saved) = load_peer_trust()? {
            if &saved == trust {
                return Ok(());
            }
            return Err(AppError::Protocol(
                "protected peer trust already exists and may not be silently replaced".into(),
            ));
        }
        set_generic_password(
            KEYCHAIN_SERVICE,
            KEYCHAIN_TRUST_ACCOUNT,
            &encode_trust(trust)?,
        )
        .map_err(|error| {
            AppError::PermissionDenied(format!("macOS Keychain could not save peer trust: {error}"))
        })
    }

    pub(super) fn reset_peer_trust() -> Result<()> {
        use security_framework::passwords::delete_generic_password;

        match delete_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_TRUST_ACCOUNT) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(AppError::PermissionDenied(format!(
                "macOS Keychain could not reset peer trust: {error}"
            ))),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::*;

    pub(super) fn load_or_create() -> Result<StaticKeypair> {
        Err(AppError::ConfigInvalid(
            "the GUI agent identity store supports macOS and Windows only".into(),
        ))
    }

    pub(super) fn load_peer_trust() -> Result<Option<PeerTrust>> {
        Err(AppError::ConfigInvalid(
            "the GUI peer trust store supports macOS and Windows only".into(),
        ))
    }

    pub(super) fn save_peer_trust(_trust: &PeerTrust) -> Result<()> {
        Err(AppError::ConfigInvalid(
            "the GUI peer trust store supports macOS and Windows only".into(),
        ))
    }

    pub(super) fn reset_peer_trust() -> Result<()> {
        Err(AppError::ConfigInvalid(
            "the GUI peer trust store supports macOS and Windows only".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_record_round_trip() {
        let keypair = StaticKeypair::generate().expect("keypair");
        assert_eq!(decode(&encode(&keypair)).expect("decode"), keypair);
    }

    #[test]
    fn corrupt_identity_record_is_rejected() {
        let error = decode(b"not an identity").expect_err("must reject");
        assert!(error.to_string().contains("corrupted"));
    }

    #[test]
    fn peer_trust_record_round_trip() {
        let trust = PeerTrust {
            instance_id: Uuid::new_v4(),
            public_key: "test-public-key".into(),
        };
        assert_eq!(decode_trust(&encode_trust(&trust).unwrap()).unwrap(), trust);
    }
}
