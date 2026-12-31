mod rich;
mod session;
mod source;
mod sync;
mod telegram;

use std::time::Duration;

use anyhow::{Context, bail};
use feed_core::{optional_env, required_env};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::session::EncryptedSession;
use crate::source::SourceError;
use crate::sync::{Limits, sync_once};
use crate::telegram::Telegram;

const USAGE: &str = "Использование:
  collector login   войти в Telegram (один раз)
  collector run     собирать посты";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,collector=info".into()),
        )
        .init();

    match std::env::args().nth(1).as_deref() {
        Some("login") => login().await,
        Some("run") => run().await,
        _ => bail!("{USAGE}"),
    }
}

fn telegram() -> anyhow::Result<Telegram> {
    let api_id = required_env("TG_API_ID")?
        .trim()
        .parse()
        .context("TG_API_ID должен быть числом")?;
    let path = optional_env("SESSION_PATH").unwrap_or_else(|| "telegram.session".into());
    let session = EncryptedSession::open(path, &required_env("SESSION_KEY")?)?;
    let chats = optional_env("CHATS").map_or(Vec::new(), |v| chat_names(&v));
    Ok(Telegram::connect(session, api_id, chats))
}

async fn login() -> anyhow::Result<()> {
    let api_hash = required_env("TG_API_HASH")?;
    let id = telegram()?.login(api_hash.trim()).await?;
    println!("Вход выполнен. Впишите в .env: OWNER_ID={id}");
    Ok(())
}

/// Имена чатов через запятую: `tondev`, `@tondev` или `https://t.me/tondev`.
fn chat_names(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter_map(|name| name.trim().trim_end_matches('/').rsplit(['/', '@']).next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Боты пишут номер канала с приставкой -100, в базе он хранится без неё.
fn channel_id(value: &str) -> anyhow::Result<i64> {
    let value = value.trim();
    value
        .strip_prefix("-100")
        .unwrap_or(value)
        .parse()
        .context("CHANNEL_ID должен быть числом")
}

async fn run() -> anyhow::Result<()> {
    let minutes: u64 = optional_env("POLL_MINUTES")
        .map_or(Ok(10), |v| v.trim().parse())
        .context("POLL_MINUTES должен быть целым числом")?;
    let interval = Duration::from_secs(minutes.max(1) * 60);
    let service_channel = optional_env("CHANNEL_ID")
        .map(|v| channel_id(&v))
        .transpose()?;
    let pool = feed_core::connect(&required_env("DATABASE_URL")?).await?;
    let telegram = telegram()?;
    if !telegram.is_authorized().await? {
        bail!("вход в Telegram не выполнен, запустите: collector login");
    }

    let limits = Limits {
        first_time: 20,
        first_time_max: 1000,
        per_pass: 100,
        chat_per_pass: 1000,
        pause: Duration::from_secs(1),
        details_pause: Duration::from_millis(300),
        service_channel,
        mark_read: optional_env("MARK_READ").is_some_and(|v| v.trim() == "1"),
    };
    let work = async {
        loop {
            let mut delay = interval;
            match sync_once(&pool, &telegram, &limits).await {
                Ok(r) => tracing::info!(
                    "каналов: {}, новых постов: {}, сообщений в чатах: {}, оформлено: {}, не прочитано в Telegram: {}, отмечено каналов: {}, с ошибкой: {}",
                    r.channels,
                    r.posts,
                    r.messages,
                    r.details,
                    r.unread,
                    r.marked,
                    r.failed
                ),
                Err(SourceError::Wait(wait)) => {
                    tracing::warn!("Telegram просит подождать {} с", wait.as_secs());
                    delay = delay.max(wait);
                }
                Err(e @ SourceError::LoggedOut) => return Err(e.into()),
                Err(SourceError::Other(e)) => tracing::error!("обход не удался: {e:#}"),
            }
            tokio::time::sleep(delay).await;
        }
    };

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = work => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chats_are_named_in_any_usual_way() {
        assert_eq!(
            chat_names("tondev, @rust_ru,https://t.me/some/ ,"),
            ["tondev", "rust_ru", "some"]
        );
        assert!(chat_names(" ").is_empty());
    }
}
