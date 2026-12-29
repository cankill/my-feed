//! Общее для всех программ: подключение к базе, посты и свайпы.

pub mod posts;

use anyhow::Context;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// Подключается к базе и применяет недостающие миграции.
///
/// Сборщик и API могут стартовать одновременно: sqlx сам блокирует базу на время миграций.
pub async fn connect(database_url: &str) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(database_url)
        .await
        .context("не удалось подключиться к базе")?;
    MIGRATOR
        .run(&pool)
        .await
        .context("не удалось применить миграции")?;
    Ok(pool)
}

/// Обязательная переменная окружения. Пустая считается незаданной.
pub fn required_env(name: &str) -> anyhow::Result<String> {
    optional_env(name).with_context(|| format!("не задана переменная {name}, см. .env.example"))
}

pub fn optional_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Ссылка на оригинал. У закрытых каналов она откроется только у подписчиков.
pub fn post_url(channel_id: i64, username: Option<&str>, message_id: i32) -> String {
    match username {
        Some(name) => format!("https://t.me/{name}/{message_id}"),
        None => format!("https://t.me/c/{channel_id}/{message_id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_public_and_private_channels() {
        assert_eq!(post_url(5, Some("rust"), 7), "https://t.me/rust/7");
        assert_eq!(post_url(5, None, 7), "https://t.me/c/5/7");
    }
}
