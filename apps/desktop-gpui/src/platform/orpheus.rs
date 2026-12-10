//! Per-user Windows registration for the Orpheus activation URI.

use anyhow::{Context, Result, ensure};
use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY,
            REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegDeleteTreeW, RegGetValueW, RegSetValueExW,
        },
        UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
    },
    core::PCWSTR,
};

const SCHEME_KEY: &str = r"Software\Classes\orpheus";
const COMMAND_KEY: &str = r"Software\Classes\orpheus\shell\open\command";
const OWNER_VALUE: &str = "SumiDesktop.ProtocolOwner";
const OWNER_ID: &str = "SumiDesktop-GPUI-Orpheus-v1";

pub(super) fn set_enabled(enabled: bool) -> Result<()> {
    let executable = std::env::current_exe().context("locate the running Sumi executable")?;
    let executable = executable
        .to_str()
        .context("the running Sumi executable path is not valid Unicode")?;
    let command = registration_command(executable);
    if enabled {
        register(&command)
    } else {
        unregister(&command)
    }
}

fn registration_command(executable: &str) -> String {
    format!("\"{executable}\" --orpheus-uri \"%1\"")
}

fn register(command: &str) -> Result<()> {
    let (scheme, created) = create_key(SCHEME_KEY)?;
    let existing = read_string(COMMAND_KEY, "")?;
    let owner = read_string(SCHEME_KEY, OWNER_VALUE)?;
    ensure!(
        created || owner.as_deref() == Some(OWNER_ID) || existing.as_deref() == Some(command),
        "the Orpheus protocol is already registered by another application; Sumi did not replace it"
    );
    let registration = (|| {
        let (command_key, _) = create_key(COMMAND_KEY)?;
        set_string(&command_key, "", command)?;
        set_string(&scheme, "", "URL:Orpheus Protocol")?;
        set_string(&scheme, "URL Protocol", "")?;
        set_string(&scheme, OWNER_VALUE, OWNER_ID)?;
        notify_shell();
        Ok(())
    })();
    if registration.is_err() {
        // Remove only a key created by this call. If another process raced
        // us, `created` is false and the key is left untouched.
        drop(scheme);
        if created && let Err(error) = delete_scheme() {
            log::warn!("Could not remove partial Orpheus registration: {error:#}");
        }
    }
    registration
}

fn unregister(command: &str) -> Result<()> {
    if matches!(
        read_string(SCHEME_KEY, OWNER_VALUE),
        Ok(Some(owner)) if owner == OWNER_ID
    ) {
        delete_scheme()?;
        notify_shell();
        return Ok(());
    }
    if matches!(read_string(COMMAND_KEY, ""), Ok(Some(existing)) if existing == command) {
        delete_scheme()?;
        notify_shell();
    }
    Ok(())
}

fn delete_scheme() -> Result<()> {
    let key = wide(SCHEME_KEY);
    // SAFETY: the subkey is NUL-terminated and rooted at HKCU. The caller
    // verifies the registered command is exactly Sumi's command first.
    let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
    ensure_success(result.0, "remove the Orpheus protocol registration")
}

fn create_key(path: &str) -> Result<(RegistryKey, bool)> {
    let path = wide(path);
    let mut key = HKEY::default();
    let mut disposition = Default::default();
    // SAFETY: inputs are valid NUL-terminated strings; output `key` is live.
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut key,
            Some(&mut disposition),
        )
    };
    ensure_success(result.0, "create the Orpheus protocol registration")?;
    Ok((RegistryKey(key), disposition == REG_CREATED_NEW_KEY))
}

fn read_string(path: &str, name: &str) -> Result<Option<String>> {
    let path = wide(path);
    let name = wide(name);
    let mut byte_count = 0u32;
    // SAFETY: both strings are NUL-terminated and `byte_count` is a live
    // output slot. No data pointer is supplied for this size query.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_count),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    ensure_success(result.0, "read the Orpheus protocol command")?;
    ensure!(
        byte_count <= 32 * 1024,
        "Orpheus registry value is too large"
    );
    let mut bytes = vec![0u8; byte_count as usize];
    // SAFETY: `bytes` has the size returned by the previous query. The
    // registry value can change concurrently, so the second call is checked.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut byte_count),
        )
    };
    ensure_success(result.0, "read the Orpheus protocol command")?;
    ensure!(
        byte_count as usize <= bytes.len(),
        "Orpheus registry value changed size"
    );
    bytes.truncate(byte_count as usize);
    ensure!(
        bytes.len().is_multiple_of(2),
        "Orpheus registry value has invalid UTF-16"
    );
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect::<Vec<_>>();
    Ok(Some(
        String::from_utf16(&units).context("decode the Orpheus protocol command")?,
    ))
}

fn set_string(key: &RegistryKey, name: &str, value: &str) -> Result<()> {
    let name = wide(name);
    let data = wide(value);
    // SAFETY: `data` is a live UTF-16 buffer for the duration of the call.
    let bytes = unsafe {
        std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * size_of::<u16>())
    };
    // SAFETY: `key` is a live registry handle and `name` is NUL-terminated.
    let result =
        unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
    ensure_success(result.0, "write the Orpheus protocol registration")
}

fn ensure_success(code: u32, operation: &str) -> Result<()> {
    ensure!(
        code == ERROR_SUCCESS.0,
        "{operation} failed with Windows error {code}"
    );
    Ok(())
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn notify_shell() {
    // SAFETY: the association-change notification has no pointer payload.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

struct RegistryKey(HKEY);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: this wrapper uniquely owns the handle returned by a
        // successful RegCreateKeyExW call.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::registration_command;

    #[test]
    fn protocol_command_quotes_executable_and_uri_placeholder() {
        assert_eq!(
            registration_command(r"C:\Program Files\Sumi\sumi.exe"),
            r#""C:\Program Files\Sumi\sumi.exe" --orpheus-uri "%1""#
        );
    }
}
