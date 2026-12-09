use crate::credential_protection::{protect, unprotect};

use super::{DbError, DbResult};

pub(super) fn seal_text(value: &str) -> DbResult<Vec<u8>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    protect(value.as_bytes()).map_err(|error| DbError::io("Protect local credential", error))
}

pub(super) fn open_text(ciphertext: &[u8]) -> std::io::Result<String> {
    if ciphertext.is_empty() {
        return Ok(String::new());
    }
    let value = unprotect(ciphertext)?;
    String::from_utf8(value).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid local credential")
    })
}
