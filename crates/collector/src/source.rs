//! Откуда берутся посты. Остальной сборщик не знает про конкретную библиотеку Telegram.

use std::time::Duration;

use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub id: i64,
    pub title: String,
    pub username: Option<String>,
    /// Номер последнего сообщения. Если он не вырос, канал можно не читать.
    pub latest_message_id: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Audio,
    File,
    Poll,
    Other,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::File => "file",
            Self::Poll => "poll",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub message_id: i32,
    pub grouped_id: Option<i64>,
    pub posted_at: DateTime<Utc>,
    pub text: String,
    /// Адреса, спрятанные под словами и кнопками.
    pub links: Vec<String>,
    pub media: Option<MediaKind>,
}

#[derive(Debug, Default)]
pub struct Batch {
    pub posts: Vec<Post>,
    /// Последнее просмотренное сообщение, включая служебные, которых нет в `posts`.
    pub last_seen_id: Option<i32>,
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("Telegram просит подождать {} с", .0.as_secs())]
    Wait(Duration),
    #[error("Telegram завершил сессию, войдите заново: collector login")]
    LoggedOut,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub trait Source {
    fn channels(&self) -> impl Future<Output = Result<Vec<Channel>, SourceError>> + Send;

    /// Посты новее `after`. Без `after` — последние `limit` постов канала.
    fn posts(
        &self,
        channel_id: i64,
        after: Option<i32>,
        limit: usize,
    ) -> impl Future<Output = Result<Batch, SourceError>> + Send;
}
