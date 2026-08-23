// SPDX-License-Identifier: GPL-3.0-only

use crate::error::Result;

pub fn set_enabled(enabled: bool) -> Result<()> {
    platform::set_enabled(enabled)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::{os::windows::ffi::OsStrExt, ptr};

    use windows_sys::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
            RegOpenKeyExW, RegSetValueExW,
        },
    };

    use crate::error::{AppError, Result};

    const VALUE_NAME: &str = "monitor-kvm";
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub(super) fn set_enabled(enabled: bool) -> Result<()> {
        let mut key: HKEY = ptr::null_mut();
        let run_key = wide(RUN_KEY);
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                run_key.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if status != 0 {
            return Err(registry_error("open the current-user startup key", status));
        }

        let value_name = wide(VALUE_NAME);
        let status = if enabled {
            let executable = std::env::current_exe().map_err(|error| {
                AppError::ConfigInvalid(format!("locate the GUI executable: {error}"))
            })?;
            let command = format!("\"{}\"", executable.display());
            let command = wide(&command);
            unsafe {
                RegSetValueExW(
                    key,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    command.as_ptr().cast(),
                    (command.len() * size_of::<u16>()) as u32,
                )
            }
        } else {
            unsafe { RegDeleteValueW(key, value_name.as_ptr()) }
        };
        unsafe {
            RegCloseKey(key);
        }

        if status == 0 || (!enabled && status == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(registry_error("update launch at login", status))
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(Some(0))
            .collect()
    }

    fn registry_error(operation: &str, status: u32) -> AppError {
        AppError::ConfigInvalid(format!("could not {operation} (Windows error {status})"))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{fs, path::PathBuf};

    use directories::BaseDirs;

    use crate::error::{AppError, Result};

    const LABEL: &str = "dev.monitor-kvm.agent";

    pub(super) fn set_enabled(enabled: bool) -> Result<()> {
        let path = launch_agent_path()?;
        if !enabled {
            match fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => {
                    return Err(AppError::ConfigInvalid(format!(
                        "remove {}: {error}",
                        path.display()
                    )));
                }
            }
        }

        let executable = std::env::current_exe().map_err(|error| {
            AppError::ConfigInvalid(format!("locate the GUI executable: {error}"))
        })?;
        let parent = path.parent().ok_or_else(|| {
            AppError::ConfigInvalid("could not locate the LaunchAgents directory".into())
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            AppError::ConfigInvalid(format!("create {}: {error}", parent.display()))
        })?;

        let escaped = xml_escape(&executable.to_string_lossy());
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>Label</key><string>{LABEL}</string>\n\
             <key>ProgramArguments</key><array><string>{escaped}</string></array>\n\
             <key>RunAtLoad</key><true/>\n\
             <key>ProcessType</key><string>Interactive</string>\n\
             </dict></plist>\n"
        );
        fs::write(&path, plist)
            .map_err(|error| AppError::ConfigInvalid(format!("write {}: {error}", path.display())))
    }

    fn launch_agent_path() -> Result<PathBuf> {
        let home = BaseDirs::new()
            .ok_or_else(|| AppError::ConfigInvalid("could not locate the home directory".into()))?;
        Ok(home
            .home_dir()
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    fn xml_escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn launch_agent_values_are_xml_escaped() {
            assert_eq!(xml_escape("A&B<\"C\">"), "A&amp;B&lt;&quot;C&quot;&gt;");
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use crate::error::{AppError, Result};

    pub(super) fn set_enabled(_enabled: bool) -> Result<()> {
        Err(AppError::ConfigInvalid(
            "launch at login is supported only on macOS and Windows".into(),
        ))
    }
}
