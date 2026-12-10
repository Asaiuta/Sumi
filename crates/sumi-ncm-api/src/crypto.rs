use std::collections::HashMap;

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit, block_padding::Pkcs7};
use crypto_bigint::{
    BoxedUint, Odd,
    modular::{BoxedMontyForm, BoxedMontyParams},
};
use md5::{Digest, Md5};
use rand::Rng;
use rsa::{PublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};
use serde_json::Value;

use crate::NcmApiError;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128EcbEnc = ecb::Encryptor<aes::Aes128>;
type Aes128EcbDec = ecb::Decryptor<aes::Aes128>;

const IV: &[u8] = b"0102030405060708";
const PRESET_KEY: &[u8] = b"0CoJUm6Qyw8W8jud";
const LINUXAPI_KEY: &[u8] = b"rFgB&h#%2?^eDg:Q";
const EAPI_KEY: &[u8] = b"e82ckenh8dichen8";
const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const PUBLIC_KEY_DER_B64: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQDgtQn2JZ34ZC28NWYpAUd98iZ37BUrX/aKzmFbt7clFSs6sXqHauqKWqdtLkF2KexO40H1YTX8z2lSgBBOAxLsvaklV8k4cBFK9snQXE9/DDaFt6Rr7iVZMldczhC0JNgTz+SHXT6CBHuX3e9SdB1Ua44oncaTWz7OBGLbCiK45wIDAQAB";

pub(crate) fn encrypt_weapi(data: &Value) -> Result<HashMap<String, String>, NcmApiError> {
    let mut rng = rand::thread_rng();
    let secret_key = (0..16)
        .map(|_| BASE62[rng.gen_range(0..BASE62.len())] as char)
        .collect::<String>();
    encrypt_weapi_with_secret(data, &secret_key)
}

fn encrypt_weapi_with_secret(
    data: &Value,
    secret_key: &str,
) -> Result<HashMap<String, String>, NcmApiError> {
    use base64::Engine;
    let plaintext = serde_json::to_vec(data)?;
    let first = aes_cbc_encrypt(&plaintext, PRESET_KEY)?;
    let first_base64 = base64::engine::general_purpose::STANDARD.encode(first);
    let params = aes_cbc_encrypt(first_base64.as_bytes(), secret_key.as_bytes())?;

    let der = base64::engine::general_purpose::STANDARD
        .decode(PUBLIC_KEY_DER_B64)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    let public_key = PublicKey::from_public_key_der(&der)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    let reversed_key = secret_key.chars().rev().collect::<String>();
    let encrypted_key = rsa_no_padding(reversed_key.as_bytes(), &public_key)?;

    Ok(HashMap::from([
        (
            "params".into(),
            base64::engine::general_purpose::STANDARD.encode(params),
        ),
        ("encSecKey".into(), hex::encode(encrypted_key)),
    ]))
}

pub(crate) fn encrypt_eapi(
    uri: &str,
    data: &Value,
) -> Result<HashMap<String, String>, NcmApiError> {
    let text = serde_json::to_string(data)?;
    let signature_input = format!("nobody{uri}use{text}md5forencrypt");
    let signature = format!("{:x}", Md5::digest(signature_input.as_bytes()));
    let plaintext = format!("{uri}-36cd479b6b5-{text}-36cd479b6b5-{signature}");
    let ciphertext = aes_ecb_encrypt(plaintext.as_bytes(), EAPI_KEY)?;
    Ok(HashMap::from([(
        "params".into(),
        hex::encode_upper(ciphertext),
    )]))
}

pub(crate) fn encrypt_linuxapi(data: &Value) -> Result<HashMap<String, String>, NcmApiError> {
    let plaintext = serde_json::to_vec(data)?;
    let ciphertext = aes_ecb_encrypt(&plaintext, LINUXAPI_KEY)?;
    Ok(HashMap::from([(
        "eparams".into(),
        hex::encode_upper(ciphertext),
    )]))
}

pub(crate) fn decrypt_eapi_response(bytes: &[u8]) -> Result<Value, NcmApiError> {
    let cipher = Aes128EcbDec::new(EAPI_KEY.into());
    let plaintext = cipher
        .decrypt_padded_vec_mut::<Pkcs7>(bytes)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    serde_json::from_slice(&plaintext).map_err(NcmApiError::Decode)
}

fn aes_cbc_encrypt(plaintext: &[u8], key: &[u8]) -> Result<Vec<u8>, NcmApiError> {
    let cipher = Aes128CbcEnc::new_from_slices(key, IV)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext))
}

fn aes_ecb_encrypt(plaintext: &[u8], key: &[u8]) -> Result<Vec<u8>, NcmApiError> {
    let cipher = Aes128EcbEnc::new_from_slice(key)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    Ok(cipher.encrypt_padded_vec_mut::<Pkcs7>(plaintext))
}

pub(crate) fn rsa_modpow_no_padding(
    plaintext: &[u8],
    exponent: &[u8],
    modulus: &[u8],
) -> Result<Vec<u8>, NcmApiError> {
    let bits = u32::try_from(
        modulus
            .len()
            .checked_mul(8)
            .ok_or_else(|| NcmApiError::Crypto("RSA modulus size overflowed".into()))?,
    )
    .map_err(|_| NcmApiError::Crypto("RSA modulus is too large".into()))?;
    let modulus = BoxedUint::from_be_slice(modulus, bits)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    let exponent = BoxedUint::from_be_slice(exponent, bits)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    let message = BoxedUint::from_be_slice(plaintext, bits)
        .map_err(|error| NcmApiError::Crypto(error.to_string()))?;
    if message >= modulus {
        return Err(NcmApiError::Crypto(
            "WeAPI secret exceeded the RSA modulus".into(),
        ));
    }

    let odd_modulus = Odd::new(modulus.clone())
        .into_option()
        .ok_or_else(|| NcmApiError::Crypto("RSA modulus must be odd".into()))?;
    let params = BoxedMontyParams::new(odd_modulus);
    let ciphertext = BoxedMontyForm::new(message, &params)
        .pow(&exponent)
        .retrieve()
        .to_be_bytes_trimmed_vartime();
    let width = bits.div_ceil(8) as usize;
    if ciphertext.len() > width {
        return Err(NcmApiError::Crypto(
            "WeAPI RSA output exceeded the modulus width".into(),
        ));
    }
    let mut output = vec![0; width - ciphertext.len()];
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

fn rsa_no_padding(plaintext: &[u8], public_key: &PublicKey) -> Result<Vec<u8>, NcmApiError> {
    let ciphertext =
        rsa_modpow_no_padding(plaintext, &public_key.e_bytes(), &public_key.n_bytes())?;
    let width = public_key.size();
    if ciphertext.len() > width {
        return Err(NcmApiError::Crypto(
            "WeAPI RSA output exceeded the modulus width".into(),
        ));
    }
    let mut output = vec![0; width - ciphertext.len()];
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

    #[test]
    fn eapi_payload_can_be_decrypted_to_its_request() {
        let data = serde_json::json!({"id":"123", "level":"exhigh"});
        let encrypted = encrypt_eapi("/api/song/test", &data).unwrap();
        let cipher = Aes128EcbDec::new(EAPI_KEY.into());
        let bytes = hex::decode(&encrypted["params"]).unwrap();
        let plaintext = cipher.decrypt_padded_vec_mut::<Pkcs7>(&bytes).unwrap();
        let text = String::from_utf8(plaintext).unwrap();
        assert!(text.contains("/api/song/test-36cd479b6b5-"));
        assert!(text.contains("\"level\":\"exhigh\""));
    }

    #[test]
    fn weapi_request_contains_encrypted_fields() {
        let encrypted = encrypt_weapi(&serde_json::json!({"id":123})).unwrap();
        assert_eq!(encrypted["encSecKey"].len(), 256);
        assert!(!encrypted["params"].is_empty());
    }

    #[test]
    fn rsa_modpow_matches_a_known_vector_and_keeps_modulus_width() {
        // Textbook RSA: 65^17 mod 3233 = 2790 (0x0ae6).
        assert_eq!(
            rsa_modpow_no_padding(&[65], &[17], &[0x0c, 0xa1]).unwrap(),
            [0x0a, 0xe6]
        );
    }

    #[test]
    fn weapi_second_layer_encrypts_base64_of_first_layer() {
        use base64::Engine;

        let data = serde_json::json!({"id":123,"csrf_token":""});
        let secret_key = "0123456789abcdef";
        let encrypted = encrypt_weapi_with_secret(&data, secret_key).unwrap();

        let second_layer = base64::engine::general_purpose::STANDARD
            .decode(&encrypted["params"])
            .unwrap();
        let second_layer_cipher = Aes128CbcDec::new_from_slices(secret_key.as_bytes(), IV).unwrap();
        let first_base64 = second_layer_cipher
            .decrypt_padded_vec_mut::<Pkcs7>(&second_layer)
            .unwrap();
        let first_layer = base64::engine::general_purpose::STANDARD
            .decode(first_base64)
            .unwrap();
        let first_layer_cipher = Aes128CbcDec::new_from_slices(PRESET_KEY, IV).unwrap();
        let plaintext = first_layer_cipher
            .decrypt_padded_vec_mut::<Pkcs7>(&first_layer)
            .unwrap();

        assert_eq!(plaintext, serde_json::to_vec(&data).unwrap());
    }
}
