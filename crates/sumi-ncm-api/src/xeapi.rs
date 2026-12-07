use std::io::Read;

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, block_padding::Pkcs7};
use aes::{Aes128, Aes192, Aes256};
use aes_gcm::{Aes128Gcm, Nonce, aead::Aead};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use flate2::read::GzDecoder;
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::NcmApiError;

const XEAPI_STATIC_KEY: [u8; 32] = [
    0xab, 0x1d, 0x5a, 0x43, 0x0f, 0x6b, 0xb0, 0x4a, 0x3f, 0x01, 0xe8, 0x1d, 0xdd, 0x72, 0xbd, 0x91,
    0x6d, 0x5c, 0xe5, 0x91, 0x24, 0x8a, 0xc1, 0x28, 0x71, 0x48, 0x06, 0xd7, 0xf8, 0xfb, 0x1b, 0x84,
];
const XEAPI_SIGN_KEY: &[u8] =
    b"mUHCwVNWJbunMqAHf5MImuirT6plvs6VSFW62MGHstFQxhBGdEoIhLItH3djc4+FB/OKty3+lL2rGeoFBpVe5g==";
const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct XeapiPublicKey {
    pub(crate) version: String,
    pub(crate) public_key: String,
    pub(crate) sk: String,
}

/// Builds the XEAPI C, S, and R form fields for a POST request.
pub(crate) fn encrypt_xeapi(
    uri: &str,
    data: &Value,
    public_key: &XeapiPublicKey,
    session_id: &str,
    session_key: Option<&str>,
    os: &str,
) -> Result<std::collections::HashMap<String, String>, NcmApiError> {
    let active_session_key = session_key.filter(|key| !key.is_empty());
    let dynamic_key = match active_session_key {
        Some(key) => key.as_bytes().to_vec(),
        None => random_bytes::<16>()?.to_vec(),
    };
    let plain = build_xeapi_plaintext(uri, data)?;

    // C nests static-key AES, the random XOR/rotation transform, then dynamic-key AES.
    let api_ciphertext = encrypt_ecb(&XEAPI_STATIC_KEY, &plain)?;
    let transformed = mid_transform(&api_ciphertext)?;
    let encrypted_c = encrypt_ecb(&dynamic_key, &transformed)?;

    // S carries the dynamic AES key in an X25519/AES-GCM envelope for the server.
    let encrypted_s = encrypt_session_envelope(&dynamic_key, public_key, os)?;
    let session = if active_session_key.is_some() {
        session_id
    } else {
        ""
    };
    // R carries the key version and active session identifier under the static key.
    let encrypted_r = encrypt_ecb(
        &XEAPI_STATIC_KEY,
        format!("{}|{}", public_key.version, session).as_bytes(),
    )?;

    let mut fields = std::collections::HashMap::with_capacity(3);
    fields.insert("C".to_owned(), URL_SAFE_NO_PAD.encode(encrypted_c));
    fields.insert("S".to_owned(), STANDARD.encode(encrypted_s));
    fields.insert("R".to_owned(), STANDARD.encode(encrypted_r));
    Ok(fields)
}

/// Decrypts the server's AES-ECB-wrapped XEAPI public-key document.
pub(crate) fn decrypt_public_key(encrypted_data: &str) -> Result<XeapiPublicKey, NcmApiError> {
    const MAX_KEY_DOCUMENT_BYTES: usize = 1024 * 1024;
    let encrypted = STANDARD.decode(encrypted_data).map_err(crypto_error)?;
    if encrypted.len() > MAX_KEY_DOCUMENT_BYTES {
        return Err(NcmApiError::ResponseTooLarge {
            limit: MAX_KEY_DOCUMENT_BYTES,
        });
    }
    let plain = decrypt_ecb(&XEAPI_STATIC_KEY, &encrypted)?;
    if plain.len() > MAX_KEY_DOCUMENT_BYTES {
        return Err(NcmApiError::ResponseTooLarge {
            limit: MAX_KEY_DOCUMENT_BYTES,
        });
    }
    serde_json::from_slice(&plain).map_err(NcmApiError::from)
}

/// Decrypts an XEAPI response, accepting either plain JSON or gzip-compressed JSON.
pub(crate) fn decrypt_response(bytes: &[u8], output_limit: usize) -> Result<Value, NcmApiError> {
    // XEAPI response bytes use the EAPI AES key, with optional gzip inside.
    let plain = decrypt_ecb(EAPI_KEY, bytes)?;
    if plain.len() > output_limit {
        return Err(NcmApiError::ResponseTooLarge {
            limit: output_limit,
        });
    }
    let json = if plain.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(plain.as_slice()).take(output_limit as u64 + 1);
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded).map_err(crypto_error)?;
        if decoded.len() > output_limit {
            return Err(NcmApiError::ResponseTooLarge {
                limit: output_limit,
            });
        }
        decoded
    } else {
        plain
    };
    serde_json::from_slice(&json).map_err(NcmApiError::from)
}

/// Signs the timestamp and nonce used by the XEAPI public-key handshake.
pub(crate) fn sign(timestamp: &str, nonce: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(XEAPI_SIGN_KEY)
        .expect("HMAC accepts keys of any length");
    mac.update(timestamp.as_bytes());
    mac.update(nonce.as_bytes());
    STANDARD.encode(mac.finalize().into_bytes())
}

fn build_xeapi_plaintext(uri: &str, data: &Value) -> Result<Vec<u8>, NcmApiError> {
    let object = data.as_object().ok_or_else(|| {
        NcmApiError::Crypto("XEAPI request data must be a JSON object".to_owned())
    })?;
    let parameters = object
        .iter()
        .filter(|(key, _)| key.as_str() != "e_r")
        .map(|(key, value)| (key.as_str(), form_value(value)))
        .collect::<Vec<_>>();
    let content = form_encode(&parameters);

    let url_without_fragment = uri.split('#').next().unwrap_or(uri);
    let query = url_without_fragment
        .split_once('?')
        .map(|(_, query)| query)
        .unwrap_or_default();
    let query_string = if query.is_empty() {
        "e_r=true".to_owned()
    } else {
        format!("{query}&e_r=true")
    };

    let mut fields = serde_json::Map::new();
    if !content.is_empty() {
        fields.insert("content".to_owned(), Value::String(content));
    }
    fields.insert("queryString".to_owned(), Value::String(query_string));
    serde_json::to_vec(&Value::Object(fields)).map_err(NcmApiError::from)
}

fn form_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(values) => values.iter().map(form_value).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn form_encode(parameters: &[(&str, String)]) -> String {
    let mut encoded = String::new();
    for (index, (key, value)) in parameters.iter().enumerate() {
        if index > 0 {
            encoded.push('&');
        }
        encode_form_component(key.as_bytes(), &mut encoded);
        encoded.push('=');
        encode_form_component(value.as_bytes(), &mut encoded);
    }
    encoded
}

fn encode_form_component(bytes: &[u8], output: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_') {
            output.push(char::from(byte));
        } else if byte == b' ' {
            output.push('+');
        } else {
            output.push('%');
            output.push(char::from(HEX[(byte >> 4) as usize]));
            output.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
}

fn mid_transform(ciphertext: &[u8]) -> Result<Vec<u8>, NcmApiError> {
    let random = random_bytes::<16>()?;
    // The first 16 bytes are the XOR mask and also determine the rotation amount.
    let xored = ciphertext
        .iter()
        .enumerate()
        .map(|(index, byte)| byte ^ random[index & 0x0f])
        .collect::<Vec<_>>();
    let rotation = usize::from(random[0] & 0x0f) % xored.len();

    let mut transformed = Vec::with_capacity(16 + xored.len());
    transformed.extend_from_slice(&random);
    transformed.extend_from_slice(&xored[rotation..]);
    transformed.extend_from_slice(&xored[..rotation]);
    Ok(transformed)
}

fn encrypt_session_envelope(
    dynamic_key: &[u8],
    public_key: &XeapiPublicKey,
    os: &str,
) -> Result<Vec<u8>, NcmApiError> {
    let public_key_bytes = STANDARD
        .decode(&public_key.public_key)
        .map_err(crypto_error)?;
    let server_public_key: [u8; 32] = public_key_bytes.try_into().map_err(|_| {
        NcmApiError::Crypto("XEAPI X25519 public key must contain 32 bytes".to_owned())
    })?;
    let server_public_key = PublicKey::from(server_public_key);

    // Each request uses an ephemeral X25519 pair, so the shared envelope key is not reused.
    let ephemeral_secret = StaticSecret::random_from_rng(OsRng);
    let ephemeral_public_key = PublicKey::from(&ephemeral_secret);
    let shared_secret = ephemeral_secret.diffie_hellman(&server_public_key);
    let aes_key = derive_x25519_aes_key(shared_secret.as_bytes(), ephemeral_public_key.as_bytes())?;

    let iv = random_bytes::<12>()?;
    let cipher = Aes128Gcm::new_from_slice(&aes_key).map_err(crypto_error)?;
    let nonce = Nonce::from(iv);
    let envelope = format!("{}|{}|{}", STANDARD.encode(dynamic_key), os, public_key.sk);
    let encrypted = cipher
        .encrypt(&nonce, envelope.as_bytes())
        .map_err(crypto_error)?;

    let mut output = Vec::with_capacity(32 + 12 + encrypted.len());
    output.extend_from_slice(ephemeral_public_key.as_bytes());
    output.extend_from_slice(&iv);
    output.extend_from_slice(&encrypted);
    Ok(output)
}

fn derive_x25519_aes_key(
    shared_secret: &[u8; 32],
    ephemeral_public_key: &[u8; 32],
) -> Result<[u8; 16], NcmApiError> {
    // This two-step HMAC expansion matches SPlayer-Next's HKDF-style derivation.
    let zero_salt = [0_u8; 32];
    let prk = hmac_sha256(&zero_salt, shared_secret)?;
    let mut info = [0_u8; 33];
    info[..32].copy_from_slice(ephemeral_public_key);
    info[32] = 1;
    let expanded = hmac_sha256(&prk, &info)?;
    let mut key = [0_u8; 16];
    key.copy_from_slice(&expanded[..16]);
    Ok(key)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], NcmApiError> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(crypto_error)?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}

fn encrypt_ecb(key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, NcmApiError> {
    match key.len() {
        16 => Ok(ecb::Encryptor::<Aes128>::new_from_slice(key)
            .map_err(crypto_error)?
            .encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        24 => Ok(ecb::Encryptor::<Aes192>::new_from_slice(key)
            .map_err(crypto_error)?
            .encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        32 => Ok(ecb::Encryptor::<Aes256>::new_from_slice(key)
            .map_err(crypto_error)?
            .encrypt_padded_vec_mut::<Pkcs7>(plaintext)),
        _ => Err(NcmApiError::Crypto(format!(
            "XEAPI AES key must contain 16, 24, or 32 bytes, found {}",
            key.len()
        ))),
    }
}

fn decrypt_ecb(key: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, NcmApiError> {
    match key.len() {
        16 => ecb::Decryptor::<Aes128>::new_from_slice(key)
            .map_err(crypto_error)?
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(crypto_error),
        24 => ecb::Decryptor::<Aes192>::new_from_slice(key)
            .map_err(crypto_error)?
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(crypto_error),
        32 => ecb::Decryptor::<Aes256>::new_from_slice(key)
            .map_err(crypto_error)?
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(crypto_error),
        _ => Err(NcmApiError::Crypto(format!(
            "XEAPI AES key must contain 16, 24, or 32 bytes, found {}",
            key.len()
        ))),
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], NcmApiError> {
    let mut bytes = [0_u8; N];
    OsRng.try_fill_bytes(&mut bytes).map_err(crypto_error)?;
    Ok(bytes)
}

fn crypto_error(error: impl std::fmt::Display) -> NcmApiError {
    NcmApiError::Crypto(error.to_string())
}

#[cfg(test)]
mod tests {
    use aes_gcm::{
        Aes128Gcm, Nonce,
        aead::{Aead, KeyInit as AeadKeyInit},
    };
    use base64::{
        Engine as _,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    };
    use serde_json::{Value, json};
    use x25519_dalek::{PublicKey, StaticSecret};

    use super::{
        EAPI_KEY, XEAPI_STATIC_KEY, XeapiPublicKey, decrypt_ecb, decrypt_public_key,
        decrypt_response, derive_x25519_aes_key, encrypt_ecb, encrypt_xeapi, sign,
    };
    use crate::NcmApiError;

    fn server_key() -> (StaticSecret, XeapiPublicKey) {
        let secret = StaticSecret::from([0x42; 32]);
        let public = PublicKey::from(&secret);
        (
            secret,
            XeapiPublicKey {
                version: "test-version".to_owned(),
                public_key: STANDARD.encode(public.as_bytes()),
                sk: "test-sk".to_owned(),
            },
        )
    }

    fn unpack(
        fields: &std::collections::HashMap<String, String>,
        server_secret: &StaticSecret,
    ) -> (Value, String, String, Vec<u8>, String) {
        let encrypted_s = STANDARD.decode(&fields["S"]).unwrap();
        assert!(encrypted_s.len() >= 32 + 12 + 16);
        let ephemeral_public_key =
            PublicKey::from(<[u8; 32]>::try_from(&encrypted_s[..32]).unwrap());
        let shared_secret = server_secret.diffie_hellman(&ephemeral_public_key);
        let mut ephemeral_key_bytes = [0_u8; 32];
        ephemeral_key_bytes.copy_from_slice(&encrypted_s[..32]);
        let aes_key =
            derive_x25519_aes_key(shared_secret.as_bytes(), &ephemeral_key_bytes).unwrap();

        let mut iv = [0_u8; 12];
        iv.copy_from_slice(&encrypted_s[32..44]);
        let nonce = Nonce::from(iv);
        let cipher = Aes128Gcm::new_from_slice(&aes_key).unwrap();
        let envelope = cipher.decrypt(&nonce, &encrypted_s[44..]).unwrap();
        let envelope = String::from_utf8(envelope).unwrap();
        let mut envelope_fields = envelope.splitn(3, '|');
        let dynamic_key = STANDARD.decode(envelope_fields.next().unwrap()).unwrap();
        let os = envelope_fields.next().unwrap().to_owned();
        let sk = envelope_fields.next().unwrap().to_owned();

        let encrypted_c = URL_SAFE_NO_PAD.decode(&fields["C"]).unwrap();
        let transformed = decrypt_ecb(&dynamic_key, &encrypted_c).unwrap();
        let random = &transformed[..16];
        let rotated = &transformed[16..];
        let rotation = usize::from(random[0] & 0x0f) % rotated.len();
        let mut xored = Vec::with_capacity(rotated.len());
        xored.extend_from_slice(&rotated[rotated.len() - rotation..]);
        xored.extend_from_slice(&rotated[..rotated.len() - rotation]);
        for (index, byte) in xored.iter_mut().enumerate() {
            *byte ^= random[index & 0x0f];
        }
        let plaintext = decrypt_ecb(&XEAPI_STATIC_KEY, &xored).unwrap();
        let payload: Value = serde_json::from_slice(&plaintext).unwrap();
        let metadata = String::from_utf8(
            decrypt_ecb(&XEAPI_STATIC_KEY, &STANDARD.decode(&fields["R"]).unwrap()).unwrap(),
        )
        .unwrap();
        (payload, metadata, os, dynamic_key, sk)
    }

    #[test]
    fn first_request_round_trips_with_splayer_xeapi_protocol_layout() {
        let (server_secret, public_key) = server_key();
        let fields = encrypt_xeapi(
            "/api/song?source=player",
            &json!({ "id": "123", "text": "中文", "e_r": false }),
            &public_key,
            "",
            None,
            "android",
        )
        .unwrap();

        let mut field_names = fields.keys().map(String::as_str).collect::<Vec<_>>();
        field_names.sort_unstable();
        assert_eq!(field_names, ["C", "R", "S"]);
        assert!(
            fields["C"]
                .bytes()
                .all(|byte| { byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') })
        );

        let (payload, metadata, os, dynamic_key, sk) = unpack(&fields, &server_secret);
        assert_eq!(payload["queryString"], "source=player&e_r=true");
        assert_eq!(payload["content"], "id=123&text=%E4%B8%AD%E6%96%87");
        assert_eq!(metadata, "test-version|");
        assert_eq!(os, "android");
        assert_eq!(dynamic_key.len(), 16);
        assert_eq!(sk, "test-sk");
    }

    #[test]
    fn later_request_reuses_the_session_key_and_id() {
        let (server_secret, public_key) = server_key();
        let session_key = "12345678901234567890123456789012";
        let fields = encrypt_xeapi(
            "/api/song",
            &json!({ "id": 1 }),
            &public_key,
            "session",
            Some(session_key),
            "android",
        )
        .unwrap();

        let (payload, metadata, _, dynamic_key, _) = unpack(&fields, &server_secret);
        assert_eq!(dynamic_key, session_key.as_bytes());
        assert_eq!(metadata, "test-version|session");
        assert_eq!(
            payload,
            json!({ "content": "id=1", "queryString": "e_r=true" })
        );
    }

    #[test]
    fn response_decompression_rejects_output_over_budget() {
        use std::io::Write;

        let payload = vec![b'x'; 16 * 1024];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&payload).unwrap();
        let encrypted = encrypt_ecb(EAPI_KEY, &encoder.finish().unwrap()).unwrap();
        assert!(matches!(
            decrypt_response(&encrypted, 1024),
            Err(NcmApiError::ResponseTooLarge { limit: 1024 })
        ));
    }

    #[test]
    fn public_key_and_response_documents_decrypt_from_fixtures() {
        // These synthetic documents exercise the documented wire encoding.
        let key_json = json!({
            "version": "fixture-version",
            "publicKey": STANDARD.encode([0x24; 32]),
            "sk": "fixture-sk"
        });
        let encrypted_key =
            encrypt_ecb(&XEAPI_STATIC_KEY, &serde_json::to_vec(&key_json).unwrap()).unwrap();
        let decoded = decrypt_public_key(&STANDARD.encode(encrypted_key)).unwrap();
        assert_eq!(decoded.version, "fixture-version");
        assert_eq!(decoded.public_key, STANDARD.encode([0x24; 32]));
        assert_eq!(decoded.sk, "fixture-sk");

        let response = json!({ "code": 200, "data": [{ "url": "fixture" }] });
        let encrypted_response =
            encrypt_ecb(EAPI_KEY, &serde_json::to_vec(&response).unwrap()).unwrap();
        assert_eq!(
            decrypt_response(&encrypted_response, 1024).unwrap(),
            response
        );
    }

    #[test]
    fn response_decryption_accepts_gzip_payloads() {
        use std::io::Write;

        let response = json!({ "code": 200, "message": "fixture" });
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(&serde_json::to_vec(&response).unwrap())
            .unwrap();
        let compressed = encoder.finish().unwrap();
        let encrypted = encrypt_ecb(EAPI_KEY, &compressed).unwrap();

        assert_eq!(decrypt_response(&encrypted, 1024).unwrap(), response);
    }

    #[test]
    fn signature_matches_fixed_splayer_algorithm_vector() {
        // The expected digest is calculated from the fixed key and concatenated input.
        assert_eq!(
            sign("1700000000000", "1234567890123456"),
            "AfwKXk83sQ/wAKzoswSsn7/DgRvQ6zfI4O5eOSKnkIA="
        );
    }
}
