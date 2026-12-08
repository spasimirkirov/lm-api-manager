//! Log lines to stderr (Pal Engine keeps them in its log). Every line passes through `redact`:
//! no stored key ever reaches a log, even by accident.

use std::sync::{OnceLock, RwLock};

use regex::Regex;

static SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Strings that look like API keys of the common providers.
fn key_like() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"\b(?:sk|gsk|xai|sk-ant|sk-or)-[A-Za-z0-9_\-*.]{8,}|\bAIza[0-9A-Za-z_\-]{20,}").unwrap()
    })
}

pub fn set_secrets(keys: Vec<String>) {
    if let Ok(mut secrets) = SECRETS.write() {
        *secrets = keys;
    }
}

pub fn redact(text: &str, keys: &[String]) -> String {
    let mut out = text.to_string();
    for key in keys {
        if key.chars().count() >= 4 {
            out = out.replace(key.as_str(), "[redacted]");
        }
    }
    key_like().replace_all(&out, "[redacted]").into_owned()
}

pub fn log(level: &str, message: &str) {
    let secrets = SECRETS.read().map(|s| s.clone()).unwrap_or_default();
    eprintln!("{level} {}", redact(message, &secrets));
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::logging::log("INFO", &format!($($arg)*)) };
}

#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => { $crate::logging::log("WARNING", &format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_key_like_strings_are_removed() {
        let keys = vec!["my-own-secret-123".to_string()];
        let text = redact("bad my-own-secret-123 and sk-abcdefghijkl and AIzaSyA1234567890123456789", &keys);
        assert_eq!(text, "bad [redacted] and [redacted] and [redacted]");
        assert_eq!(redact("nothing here", &[]), "nothing here");
    }
}
