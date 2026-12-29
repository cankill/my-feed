//! Файлы для телефона лежат в Telegram только зашифрованными (AES-256-GCM).
//! Расшифровать или подделать их может лишь тот, у кого есть FEED_KEY.
//!
//! Снаружи файл выглядит как скрипт `feedFile("…base64…")`: прочитать файл через fetch
//! Telegram странице не даёт (нет заголовка CORS), а подключить как скрипт — даёт.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const NONCE_LEN: usize = 12;
const BEFORE: &str = "feedFile(\"";
const AFTER: &str = "\")";

pub struct Crypt(Aes256Gcm);

impl Crypt {
    pub fn new(key_hex: &str) -> anyhow::Result<Self> {
        let mut key = [0u8; 32];
        hex::decode_to_slice(key_hex.trim(), &mut key)
            .context("FEED_KEY должен состоять из 64 шестнадцатеричных символов")?;
        Ok(Self(Aes256Gcm::new(&key.into())))
    }

    /// `name` — имя файла: зашифрованную ленту нельзя выдать за файл свайпов.
    pub fn seal(&self, name: &str, plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        let nonce: [u8; NONCE_LEN] = rand::random();
        let payload = Payload {
            msg: plain,
            aad: name.as_bytes(),
        };
        let sealed = self
            .0
            .encrypt(&Nonce::from(nonce), payload)
            .map_err(|_| anyhow!("не удалось зашифровать {name}"))?;
        let text = STANDARD.encode([nonce.as_slice(), &sealed].concat());
        Ok(format!("{BEFORE}{text}{AFTER}").into_bytes())
    }

    pub fn open(&self, name: &str, bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
        let error =
            || anyhow!("не удалось расшифровать {name}: на телефоне другой код подключения?");
        let bytes = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.strip_prefix(BEFORE)?.strip_suffix(AFTER))
            .and_then(|text| STANDARD.decode(text).ok())
            .ok_or_else(error)?;
        let (nonce, sealed) = bytes.split_first_chunk::<NONCE_LEN>().ok_or_else(error)?;
        let payload = Payload {
            msg: sealed,
            aad: name.as_bytes(),
        };
        self.0
            .decrypt(&Nonce::from(*nonce), payload)
            .map_err(|_| error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_key_and_name_open_a_file() {
        let crypt = Crypt::new(&"0a".repeat(32)).unwrap();
        let sealed = crypt.seal("feed.bin", b"text").unwrap();
        assert_eq!(crypt.open("feed.bin", &sealed).unwrap(), b"text");
        assert!(crypt.open("swipes.bin", &sealed).is_err());
        assert!(
            Crypt::new(&"0b".repeat(32))
                .unwrap()
                .open("feed.bin", &sealed)
                .is_err()
        );
        assert!(crypt.open("feed.bin", b"short").is_err());
        assert!(crypt.open("feed.bin", b"feedFile(\"AAAA\")").is_err());
        assert!(Crypt::new("abc").is_err());
    }
}
