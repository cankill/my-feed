//! Откуда берутся посты. Остальной сборщик не знает про конкретную библиотеку Telegram.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub id: i64,
    pub title: String,
    pub username: Option<String>,
    /// Номер последнего сообщения. Если он не вырос, канал можно не читать.
    pub latest_message_id: i32,
    /// Сколько сообщений в канале ещё не прочитано в самом Telegram.
    pub unread: usize,
    /// До какого сообщения канал прочитан в самом Telegram.
    pub read_until: i32,
    /// Общий чат: собираем сообщения для выжимки, а не посты.
    pub chat: bool,
}

/// Сообщение общего чата.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub message_id: i32,
    pub author: Option<i64>,
    pub reply_to: Option<i32>,
    pub posted_at: DateTime<Utc>,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct ChatBatch {
    pub messages: Vec<ChatMessage>,
    /// Последнее просмотренное сообщение, включая служебные и картинки без подписи.
    pub last_seen_id: Option<i32>,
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

/// Размеченный кусок текста. Отступы — в единицах UTF-16, как в Telegram и в JavaScript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entity {
    pub kind: &'static str,
    pub offset: i32,
    pub length: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preview {
    pub url: String,
    pub site: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Button {
    pub text: String,
    pub url: String,
}

/// Как автор оформил пост.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Layout {
    pub entities: Vec<Entity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<Preview>,
    /// Кнопки под постом, по рядам.
    pub buttons: Vec<Vec<Button>>,
    /// Текст над картинками, а не под ними.
    pub text_first: bool,
    /// Названия приложенных файлов и песен.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: i32,
    pub height: i32,
    /// Это обложка видео.
    pub video: bool,
    pub bytes: Vec<u8>,
}

/// Свежая версия поста: автор мог его исправить.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub text: String,
    pub links: Vec<String>,
    pub layout: Layout,
    pub pictures: Vec<Picture>,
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

    /// Сообщения чата новее `after`. Без `after` — последние `limit` сообщений.
    fn messages(
        &self,
        chat_id: i64,
        after: Option<i32>,
        limit: usize,
    ) -> impl Future<Output = Result<ChatBatch, SourceError>> + Send;

    /// Оформление и картинки поста. `None` — пост удалён.
    fn details(
        &self,
        channel_id: i64,
        message_id: i32,
        grouped_id: Option<i64>,
    ) -> impl Future<Output = Result<Option<Details>, SourceError>> + Send;

    /// Отмечает прочитанным в Telegram всё до сообщения `until` включительно.
    fn mark_read(
        &self,
        channel_id: i64,
        until: i32,
    ) -> impl Future<Output = Result<(), SourceError>> + Send;
}
