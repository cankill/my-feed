mod bot;
mod crypt;
#[cfg(test)]
#[path = "../examples/fake_telegram.rs"]
mod fake;
mod packs;
mod setup;
mod sync;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use anyhow::{Context, bail};
use feed_core::{optional_env, required_env};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::bot::{Bot, BotError, TELEGRAM};
use crate::crypt::Crypt;
use crate::sync::Phone;

const USAGE: &str = "Использование:
  phone setup   подключить канал и получить код для телефона
  phone run     обмениваться с телефоном";

const PAUSE: Duration = Duration::from_secs(15);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,phone=info".into()),
        )
        .init();
    match std::env::args().nth(1).as_deref() {
        Some("setup") => setup().await,
        Some("run") => run().await,
        _ => bail!("{USAGE}"),
    }
}

fn number(name: &str) -> anyhow::Result<i64> {
    required_env(name)?
        .trim()
        .parse()
        .with_context(|| format!("{name} должен быть числом"))
}

fn bot(token: &str) -> anyhow::Result<Bot> {
    // Другой адрес нужен только для проверки с examples/fake_telegram.rs.
    let base = optional_env("TELEGRAM_API").unwrap_or_else(|| TELEGRAM.into());
    Bot::new(&base, token)
}

async fn setup() -> anyhow::Result<()> {
    let (token, key) = (required_env("BOT_TOKEN")?, required_env("FEED_KEY")?);
    Crypt::new(&key)?;
    let owner = number("OWNER_ID")?;
    let bot = bot(&token)?;
    let channel = match optional_env("CHANNEL_ID") {
        Some(_) => number("CHANNEL_ID")?,
        None => {
            let name = bot.username().await?;
            println!("Бот @{name} на связи. Теперь в Telegram:");
            println!("1. Создайте закрытый канал и добавьте @{name} администратором");
            println!("   с правами публиковать и изменять сообщения.");
            println!("2. Откройте чат с @{name} и нажмите «Старт».");
            println!("Жду…");
            setup::wait_for_channel(&bot, owner).await?
        }
    };
    println!("\nВпишите в .env: CHANNEL_ID={channel}");
    println!("\nКод для телефона. Никому его не показывайте:\n");
    println!("{}", setup::phone_code(&token, &key, channel, owner));
    Ok(())
}

async fn run() -> anyhow::Result<()> {
    let bot = bot(&required_env("BOT_TOKEN")?)?;
    let key = required_env("FEED_KEY")?;
    let crypt = Crypt::new(&key)?;
    let (channel, owner) = (number("CHANNEL_ID")?, number("OWNER_ID")?);
    let pool = feed_core::connect(&required_env("DATABASE_URL")?).await?;
    if let Some(url) = optional_env("PAGE_URL")
        && let Err(e) = bot.set_menu_button(owner, url.trim()).await
    {
        tracing::warn!("кнопка «Лента» не поставлена: {e}");
    }

    let mut phone = Phone::new(pool, bot, crypt, place(channel, &key), channel, owner);
    let work = async {
        loop {
            let mut pause = PAUSE;
            for error in exchange(&mut phone).await {
                if let Some(BotError::Refused {
                    retry_after: Some(s),
                    ..
                }) = error.downcast_ref()
                {
                    pause = pause.max(Duration::from_secs(*s));
                }
                tracing::error!("{error:#}");
            }
            tokio::time::sleep(pause).await;
        }
    };
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        () = work => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}

/// Метка канала и ключа. По ней видно, что старые файлы с картинками больше не годятся.
fn place(channel: i64, key: &str) -> String {
    let mut hasher = DefaultHasher::new();
    key.trim().hash(&mut hasher);
    format!("{channel}:{:016x}", hasher.finish())
}

/// Ошибка в файле с телефона не мешает выкладывать ленту, и наоборот.
async fn exchange(phone: &mut Phone) -> Vec<anyhow::Error> {
    let mut errors = Vec::new();
    match phone.pull().await {
        Ok(0) => {}
        Ok(n) => tracing::info!("решений с телефона: {n}"),
        Err(e) => errors.push(e),
    }
    match phone.push().await {
        Ok(false) => {}
        Ok(true) => tracing::info!("лента для телефона обновлена"),
        Err(e) => errors.push(e),
    }
    errors
}
