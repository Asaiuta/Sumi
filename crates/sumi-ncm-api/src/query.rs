use std::collections::HashMap;

use crate::{NcmCrypto, NcmRequestOptions};

/// Parameters for one NCM endpoint call.
#[derive(Debug, Clone, Default)]
pub struct NcmQuery {
    pub params: HashMap<String, String>,
    pub cookie: Option<String>,
    pub e_r: Option<bool>,
}

impl NcmQuery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn param(mut self, key: &str, value: &str) -> Self {
        self.params.insert(key.to_owned(), value.to_owned());
        self
    }

    pub fn cookie(mut self, cookie: &str) -> Self {
        self.cookie = Some(cookie.to_owned());
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(String::as_str)
    }

    pub fn get_or(&self, key: &str, default: &str) -> String {
        self.get(key).unwrap_or(default).to_owned()
    }

    pub fn get_i64(&self, key: &str, default: i64) -> i64 {
        self.get(key)
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some("true" | "1") => true,
            Some("false" | "0") => false,
            _ => default,
        }
    }

    pub(crate) fn options(&self, crypto: NcmCrypto) -> NcmRequestOptions {
        NcmRequestOptions {
            crypto,
            cookie: self.cookie.clone(),
            e_r: self.e_r,
        }
    }
}
