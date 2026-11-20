use anyhow::{Result, ensure};

/// The current desktop platform protects the key with the user's DPAPI identity.
#[cfg(windows)]
pub(super) fn transform(bytes: &[u8], protect: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    ensure!(bytes.len() <= 4096, "MCP secret exceeds its storage budget");
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: input is a bounded live slice; DPAPI owns output until LocalFree.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    ensure!(
        success != 0,
        "Protect or unlock MCP key: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: successful DPAPI returned cbData readable bytes and an allocation
    // which is released once after copying. It is never logged or backed up.
    let result = unsafe {
        let value = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        value
    };
    Ok(result)
}
#[cfg(not(windows))]
pub(super) fn transform(_: &[u8], _: bool) -> Result<Vec<u8>> {
    anyhow::bail!("MCP secure storage is unavailable on this desktop platform")
}
