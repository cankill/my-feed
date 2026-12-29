//! Кто пришёл. Лента личная, поэтому пускаем одного человека двумя способами:
//!
//! - `Authorization: tma <initData>` — из мини-приложения Telegram;
//! - `Authorization: key <LOCAL_KEY>` — из обычного браузера.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// Сколько действует подпись Telegram после открытия мини-приложения.
const MAX_AGE_SECS: i64 = 24 * 60 * 60;
const MIN_KEY_LEN: usize = 32;

pub struct Auth {
    telegram: Option<TelegramAuth>,
    local_key: Option<String>,
}

struct TelegramAuth {
    bot_token: String,
    owner_id: i64,
}

impl Auth {
    pub fn new(
        bot_token: Option<String>,
        owner_id: Option<i64>,
        local_key: Option<String>,
    ) -> anyhow::Result<Self> {
        let telegram = match (bot_token, owner_id) {
            (Some(bot_token), Some(owner_id)) => Some(TelegramAuth {
                bot_token,
                owner_id,
            }),
            (Some(_), None) => anyhow::bail!("задан BOT_TOKEN, но не задан OWNER_ID"),
            (None, _) => None,
        };
        if local_key.as_ref().is_some_and(|k| k.len() < MIN_KEY_LEN) {
            anyhow::bail!("LOCAL_KEY должен быть не короче {MIN_KEY_LEN} символов");
        }
        if telegram.is_none() && local_key.is_none() {
            anyhow::bail!("задайте LOCAL_KEY или BOT_TOKEN, иначе в ленту никто не войдёт");
        }
        Ok(Self {
            telegram,
            local_key,
        })
    }

    fn allows(&self, header: &str, now: i64) -> bool {
        match header.split_once(' ') {
            Some(("key", key)) => self
                .local_key
                .as_ref()
                .is_some_and(|expected| expected.as_bytes().ct_eq(key.as_bytes()).into()),
            Some(("tma", init_data)) => self
                .telegram
                .as_ref()
                .is_some_and(|t| verified_user(init_data, &t.bot_token, now) == Some(t.owner_id)),
            _ => false,
        }
    }
}

#[derive(Deserialize)]
struct User {
    id: i64,
}

/// Проверка initData по правилам Telegram:
/// <https://core.telegram.org/bots/webapps#validating-data-received-via-the-mini-app>
fn verified_user(init_data: &str, bot_token: &str, now: i64) -> Option<i64> {
    let mut fields: Vec<(String, String)> = serde_urlencoded::from_str(init_data).ok()?;
    let hash_at = fields.iter().position(|(k, _)| k == "hash")?;
    let hash = hex::decode(fields.swap_remove(hash_at).1).ok()?;
    fields.sort();
    let check_string = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");

    let secret = hmac(b"WebAppData", bot_token.as_bytes())
        .finalize()
        .into_bytes();
    hmac(&secret, check_string.as_bytes())
        .verify_slice(&hash)
        .ok()?;

    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let signed_at: i64 = field("auth_date")?.parse().ok()?;
    if now - signed_at > MAX_AGE_SECS {
        return None;
    }
    Some(serde_json::from_str::<User>(field("user")?).ok()?.id)
}

fn hmac(key: &[u8], message: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC принимает ключ любой длины");
    mac.update(message);
    mac
}

pub async fn require_owner(
    State(auth): State<Arc<Auth>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if auth.allows(header, Utc::now().timestamp()) {
        Ok(next.run(request).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "123:test";
    const NOW: i64 = 1_800_000_000;

    fn signed(user_id: i64, auth_date: i64, token: &str) -> String {
        let user = format!(r#"{{"id":{user_id},"first_name":"Имя & Ко"}}"#);
        let check = format!("auth_date={auth_date}\nquery_id=AA=\nuser={user}");
        let secret = hmac(b"WebAppData", token.as_bytes())
            .finalize()
            .into_bytes();
        let hash = hex::encode(hmac(&secret, check.as_bytes()).finalize().into_bytes());
        let date = auth_date.to_string();
        let data = serde_urlencoded::to_string([
            ("query_id", "AA="),
            ("user", &user),
            ("auth_date", &date),
            ("hash", &hash),
        ])
        .unwrap();
        format!("tma {data}")
    }

    fn auth() -> Auth {
        Auth::new(Some(TOKEN.into()), Some(42), Some("k".repeat(32))).unwrap()
    }

    #[test]
    fn owner_gets_in() {
        assert!(auth().allows(&signed(42, NOW - 60, TOKEN), NOW));
        assert!(auth().allows(&format!("key {}", "k".repeat(32)), NOW));
    }

    #[test]
    fn everyone_else_does_not() {
        let good = signed(42, NOW - 60, TOKEN);
        for header in [
            signed(43, NOW - 60, TOKEN),
            signed(42, NOW - MAX_AGE_SECS - 1, TOKEN),
            signed(42, NOW - 60, "999:other"),
            good.replace("42", "43"),
            good.replace("tma", "key"),
            format!("key {}", "x".repeat(32)),
            "key ".into(),
            "tma ".into(),
            String::new(),
        ] {
            assert!(!auth().allows(&header, NOW), "{header}");
        }
    }

    #[test]
    fn unsafe_settings_are_rejected() {
        assert!(Auth::new(None, None, None).is_err());
        assert!(Auth::new(None, None, Some("короткий".into())).is_err());
        assert!(Auth::new(Some(TOKEN.into()), None, None).is_err());
    }
}
