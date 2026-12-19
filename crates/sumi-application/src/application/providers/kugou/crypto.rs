//! Kugou Music protocol signing and AES/RSA helpers (Standard 1005 & Lite 3116).

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine;
use crypto_bigint::{
    BoxedUint, Odd,
    modular::{BoxedMontyForm, BoxedMontyParams},
};
use md5::{Digest, Md5};
use rand::Rng;
use rsa::{PublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::application::AppError;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;
type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

const WEB_SIGNING_SALT: &str = "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt";
const STANDARD_ANDROID_SALT: &str = "OIlwieks28dk2k092lksi2UIkp";
const LITE_ANDROID_SALT: &str = "LnT6xpN3khm36zse0QzvmgTZ3waWdRSA";
const STANDARD_SIGN_KEY_SALT: &str = "57ae12eb6890223e355ccfcb74edf70d";
const LITE_SIGN_KEY_SALT: &str = "185672dd44712f60bb1736df5a377e82";

const STANDARD_RSA_DER_B64: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDIAG7QOELSYoIJvTFJhMpe1s/gbjDJX51HBNnEl5HXqTW6lQ7LC8jr9fWZTwusknp+sVGzwd40MwP6U5yDE27M/X1+UR4tvOGOqp94TJtQ1EPnWGWXngpeIW5GxoQGao1rmYWAu6oi1z9XkChrsUdC6DJE5E221wf/4WLFxwAtRQIDAQAB";
const LITE_RSA_DER_B64: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDECi0Np2UR87scwrvTr72L6oO01rBbbBPriSDFPxr3Z5syug0O24QyQO8bg27+0+4kBzTBTBOZ/WWU0WryL1JSXRTXLgFVxtzIY41Pe7lPOgsfTCn5kZcvKhYKJesKnnJDNr5/abvTGf+rHG3YRwsCHcQ08/q6ifSioBszvb3QiwIDAQAB";

pub(crate) const LOGIN_STANDARD_KEY: &[u8; 32] = b"90b8382a1bb4ccdcf063102053fd75b8";
pub(crate) const LOGIN_STANDARD_IV: &[u8; 16] = b"f063102053fd75b8";
pub(crate) const LOGIN_LITE_KEY: &[u8; 32] = b"c24f74ca2820225badc01946dba4fdf7";
pub(crate) const LOGIN_LITE_IV: &[u8; 16] = b"adc01946dba4fdf7";
pub(crate) const LITE_T1_KEY: &[u8; 32] = b"5e4ef500e9597fe004bd09a46d8add98";
pub(crate) const LITE_T1_IV: &[u8; 16] = b"04bd09a46d8add98";
pub(crate) const LITE_T2_KEY: &[u8; 32] = b"fd14b35e3f81af3817a20ae7adae7020";
pub(crate) const LITE_T2_IV: &[u8; 16] = b"17a20ae7adae7020";

const ALPHANUM_LOWER: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
const ALPHANUM_UPPER: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KugouEdition {
    Standard,
    #[default]
    Lite,
}

impl KugouEdition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Lite => "lite",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" | "default" | "1005" => Some(Self::Standard),
            "lite" | "concept" | "3116" => Some(Self::Lite),
            _ => None,
        }
    }

    pub const fn appid(self) -> &'static str {
        match self {
            Self::Standard => "1005",
            Self::Lite => "3116",
        }
    }

    pub const fn clientver(self) -> &'static str {
        match self {
            Self::Standard => "20489",
            Self::Lite => "11440",
        }
    }

    pub const fn android_salt(self) -> &'static str {
        match self {
            Self::Standard => STANDARD_ANDROID_SALT,
            Self::Lite => LITE_ANDROID_SALT,
        }
    }

    pub const fn sign_key_salt(self) -> &'static str {
        match self {
            Self::Standard => STANDARD_SIGN_KEY_SALT,
            Self::Lite => LITE_SIGN_KEY_SALT,
        }
    }

    pub const fn stream_pid(self) -> &'static str {
        match self {
            Self::Standard => "2",
            Self::Lite => "411",
        }
    }

    pub const fn stream_page_id(self) -> &'static str {
        match self {
            Self::Standard => "151369488",
            Self::Lite => "967177915",
        }
    }

    pub const fn stream_ppage_id(self) -> &'static str {
        match self {
            Self::Standard => "463467626,350369493,788954147",
            Self::Lite => "356753938,823673182,967485191",
        }
    }

    fn rsa_public_key(self) -> Result<PublicKey, AppError> {
        let b64 = match self {
            Self::Standard => STANDARD_RSA_DER_B64,
            Self::Lite => LITE_RSA_DER_B64,
        };
        let der = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|error| AppError::Failed(format!("Decode Kugou RSA key: {error}")))?;
        PublicKey::from_public_key_der(&der)
            .map_err(|error| AppError::Failed(format!("Parse Kugou RSA key: {error}")))
    }
}

pub(crate) fn md5_hex(value: &[u8]) -> String {
    format!("{:x}", Md5::digest(value))
}

pub(crate) fn random_lower(len: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| ALPHANUM_LOWER[rng.gen_range(0..ALPHANUM_LOWER.len())] as char)
        .collect()
}

pub(crate) fn random_upper(len: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| ALPHANUM_UPPER[rng.gen_range(0..ALPHANUM_UPPER.len())] as char)
        .collect()
}

pub(crate) fn calculate_mid(guid: &str) -> String {
    let digest = Md5::digest(guid.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest);
    u128::from_be_bytes(bytes).to_string()
}

pub(crate) fn android_signature_for(
    edition: KugouEdition,
    params: &BTreeMap<String, String>,
    body: &str,
) -> String {
    let query = params
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<String>();
    let salt = edition.android_salt();
    md5_hex(format!("{salt}{query}{body}{salt}").as_bytes())
}

pub(crate) fn web_signature(params: &BTreeMap<String, String>, body: &str) -> String {
    let mut pairs = params
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>();
    pairs.sort();
    let joined = pairs.concat();
    md5_hex(format!("{WEB_SIGNING_SALT}{joined}{body}{WEB_SIGNING_SALT}").as_bytes())
}

pub(crate) fn sign_key(edition: KugouEdition, hash_hex: &str, mid: &str, userid: &str) -> String {
    let userid = if userid.trim().is_empty() {
        "0"
    } else {
        userid.trim()
    };
    md5_hex(
        format!(
            "{hash_hex}{}{}{mid}{userid}",
            edition.sign_key_salt(),
            edition.appid()
        )
        .as_bytes(),
    )
}

/// AES-256-CBC with PKCS7 padding returning lowercase hex (`cryptoAesEncrypt`).
pub(crate) fn aes256_cbc_encrypt_hex(
    plaintext: &[u8],
    key: &[u8; 32],
    iv: &[u8; 16],
) -> Result<String, AppError> {
    let cipher = Aes256CbcEnc::new_from_slices(key, iv)
        .map_err(|error| AppError::Failed(format!("Init Kugou AES-256 cipher: {error}")))?;
    Ok(hex::encode(
        cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext),
    ))
}

/// Encrypts with an auto-generated 16-char lowercase key whose MD5 (32 ASCII hex bytes)
/// is used as the AES-256 key and its last 16 bytes as the IV.
pub(crate) fn aes256_temp_encrypt_hex(plaintext: &[u8]) -> Result<(String, String), AppError> {
    let temp_key = random_lower(16);
    let derived = md5_hex(temp_key.as_bytes());
    let key: &[u8; 32] = derived
        .as_bytes()
        .try_into()
        .map_err(|_| AppError::Failed("Derived MD5 key length mismatch".into()))?;
    let iv: &[u8; 16] = derived.as_bytes()[16..32]
        .try_into()
        .map_err(|_| AppError::Failed("Derived MD5 IV length mismatch".into()))?;
    let hex = aes256_cbc_encrypt_hex(plaintext, key, iv)?;
    Ok((temp_key, hex))
}

/// Decrypts lowercase hex ciphertext produced with `temp_key` (`cryptoAesDecrypt`).
pub(crate) fn aes256_temp_decrypt_hex(
    hex_cipher: &str,
    temp_key: &str,
) -> Result<Vec<u8>, AppError> {
    let derived = md5_hex(temp_key.as_bytes());
    let key: &[u8; 32] = derived
        .as_bytes()
        .try_into()
        .map_err(|_| AppError::Failed("Derived MD5 key length mismatch".into()))?;
    let iv: &[u8; 16] = derived.as_bytes()[16..32]
        .try_into()
        .map_err(|_| AppError::Failed("Derived MD5 IV length mismatch".into()))?;
    let ciphertext = hex::decode(hex_cipher.trim())
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou AES hex payload: {error}")))?;
    let cipher = Aes256CbcDec::new_from_slices(key, iv)
        .map_err(|error| AppError::Failed(format!("Init Kugou AES-256 decryptor: {error}")))?;
    cipher
        .decrypt_padded_vec_mut::<Pkcs7>(&ciphertext)
        .map_err(|error| AppError::Upstream(format!("Decrypt Kugou AES payload: {error}")))
}

/// AES-128-CBC with random 6-char key (`playlistAesEncrypt`), returns `(key, base64)`.
pub(crate) fn playlist_aes_encrypt(plaintext: &[u8]) -> Result<(String, String), AppError> {
    let key_seed = random_lower(6);
    let derived = md5_hex(key_seed.as_bytes());
    let key = &derived.as_bytes()[0..16];
    let iv = &derived.as_bytes()[16..32];
    let cipher = Aes128CbcEnc::new_from_slices(key, iv)
        .map_err(|error| AppError::Failed(format!("Init Kugou AES-128 cipher: {error}")))?;
    let encrypted = cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
    Ok((
        key_seed,
        base64::engine::general_purpose::STANDARD.encode(encrypted),
    ))
}

/// Decrypts raw AES-128-CBC response bytes produced with `key_seed` (`playlistAesDecrypt`).
pub(crate) fn playlist_aes_decrypt_raw(
    ciphertext: &[u8],
    key_seed: &str,
) -> Result<Vec<u8>, AppError> {
    let derived = md5_hex(key_seed.as_bytes());
    let key = &derived.as_bytes()[0..16];
    let iv = &derived.as_bytes()[16..32];
    let cipher = Aes128CbcDec::new_from_slices(key, iv)
        .map_err(|error| AppError::Failed(format!("Init Kugou AES-128 decryptor: {error}")))?;
    cipher
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .map_err(|error| AppError::Upstream(format!("Decrypt Kugou register payload: {error}")))
}

fn rsa_modpow_block(edition: KugouEdition, block: &[u8]) -> Result<String, AppError> {
    let public_key = edition.rsa_public_key()?;
    let modulus = public_key.n_bytes();
    let exponent = public_key.e_bytes();
    let key_len = modulus.len();
    if block.len() != key_len {
        return Err(AppError::InvalidInput(
            "Kugou RSA block length mismatch".into(),
        ));
    }

    let bits = u32::try_from(key_len * 8)
        .map_err(|_| AppError::Failed("Kugou RSA modulus bit length overflow".into()))?;
    let n = BoxedUint::from_be_slice(&modulus, bits)
        .map_err(|error| AppError::Failed(format!("Build Kugou RSA modulus: {error}")))?;
    let e = BoxedUint::from_be_slice(&exponent, bits)
        .map_err(|error| AppError::Failed(format!("Build Kugou RSA exponent: {error}")))?;
    let m = BoxedUint::from_be_slice(block, bits)
        .map_err(|error| AppError::Failed(format!("Build Kugou RSA message: {error}")))?;
    let odd_n = Odd::new(n)
        .into_option()
        .ok_or_else(|| AppError::Failed("Kugou RSA modulus is not odd".into()))?;
    let params = BoxedMontyParams::new(odd_n);
    let encrypted = BoxedMontyForm::new(m, &params)
        .pow(&e)
        .retrieve()
        .to_be_bytes_trimmed_vartime();
    if encrypted.len() > key_len {
        return Err(AppError::Failed(
            "Kugou RSA output exceeded modulus width".into(),
        ));
    }
    let mut out = vec![0u8; key_len - encrypted.len()];
    out.extend_from_slice(&encrypted);
    Ok(hex::encode(out))
}

/// Right-zero-padded raw RSA (`cryptoRSAEncrypt`), output is lowercase hex.
pub(crate) fn rsa_raw_encrypt_hex(edition: KugouEdition, data: &[u8]) -> Result<String, AppError> {
    let key_len = edition.rsa_public_key()?.size();
    if data.len() > key_len {
        return Err(AppError::InvalidInput(
            "Kugou RSA payload exceeds key length".into(),
        ));
    }
    let mut padded = vec![0u8; key_len];
    padded[..data.len()].copy_from_slice(data);
    rsa_modpow_block(edition, &padded)
}

/// RSAES-PKCS1-v1_5 (`rsaEncrypt2`), output is lowercase hex.
pub(crate) fn rsa_pkcs1_encrypt_hex(
    edition: KugouEdition,
    data: &[u8],
) -> Result<String, AppError> {
    let key_len = edition.rsa_public_key()?.size();
    if data.len() + 11 > key_len {
        return Err(AppError::InvalidInput(
            "Kugou PKCS1 RSA payload exceeds key length".into(),
        ));
    }
    let ps_len = key_len - data.len() - 3;
    let mut block = Vec::with_capacity(key_len);
    block.push(0x00);
    block.push(0x02);
    let mut rng = rand::thread_rng();
    for _ in 0..ps_len {
        let mut b = 0u8;
        while b == 0 {
            b = rng.r#gen();
        }
        block.push(b);
    }
    block.push(0x00);
    block.extend_from_slice(data);
    rsa_modpow_block(edition, &block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_and_web_signatures_match_reference_vectors() {
        let query = BTreeMap::from([
            ("appid".into(), "1005".into()),
            ("mixsongid".into(), "track".into()),
        ]);
        assert_eq!(
            android_signature_for(KugouEdition::Standard, &query, ""),
            "05370f5771a7e8dcf9e0271772b465c5"
        );
        assert_ne!(
            android_signature_for(KugouEdition::Lite, &query, ""),
            android_signature_for(KugouEdition::Standard, &query, "")
        );
        let web = web_signature(&BTreeMap::from([("a".into(), "1".into())]), "");
        assert_eq!(web.len(), 32);
    }

    #[test]
    fn aes_and_rsa_helpers_round_trip() {
        let (seed, b64) = playlist_aes_encrypt(br#"{"ok":true}"#).unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(
            playlist_aes_decrypt_raw(&raw, &seed).unwrap(),
            br#"{"ok":true}"#
        );

        let (temp, hex_cipher) = aes256_temp_encrypt_hex(br#"{"token":"abc"}"#).unwrap();
        assert_eq!(
            aes256_temp_decrypt_hex(&hex_cipher, &temp).unwrap(),
            br#"{"token":"abc"}"#
        );

        for edition in [KugouEdition::Standard, KugouEdition::Lite] {
            let raw_hex = rsa_raw_encrypt_hex(edition, br#"{"key":"123"}"#).unwrap();
            assert_eq!(raw_hex.len(), 256);
            let pkcs_hex = rsa_pkcs1_encrypt_hex(edition, br#"{"aes":"abc123"}"#).unwrap();
            assert_eq!(pkcs_hex.len(), 256);
        }
    }
}
