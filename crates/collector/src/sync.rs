//! Один обход: какие каналы обновились, что в них нового, запись в базу.

use std::time::Duration;

use sqlx::PgPool;
use sqlx::types::Json;

use crate::source::{Batch, Channel, ChatBatch, Details, Source, SourceError};

pub struct Limits {
    /// Сколько последних постов взять из канала, который видим впервые.
    /// Если непрочитанных больше, берём их все, но не больше `first_time_max`.
    pub first_time: usize,
    pub first_time_max: usize,
    /// Сколько новых постов брать за раз. Остаток заберёт следующий обход.
    pub per_pass: usize,
    /// То же для сообщений общего чата.
    pub chat_per_pass: usize,
    /// Пауза между каналами, чтобы не частить запросами.
    pub pause: Duration,
    /// Пауза между постами, когда загружаем оформление и картинки.
    pub details_pause: Duration,
    /// Через этот канал телефон получает ленту: его не читаем и не показываем.
    pub service_channel: Option<i64>,
    /// Отмечать разобранные посты прочитанными в самом Telegram.
    pub mark_read: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub channels: usize,
    pub posts: usize,
    /// Сколько новых сообщений в чатах, из которых делаем выжимки.
    pub messages: usize,
    /// Скольким постам загрузили оформление.
    pub details: usize,
    /// Сколько сообщений было не прочитано в Telegram к началу обхода.
    pub unread: usize,
    /// В скольких каналах сдвинули отметку о прочтении.
    pub marked: usize,
    pub failed: usize,
}

/// Ошибка одного канала не мешает остальным. Просьба подождать и потеря сессии
/// прерывают обход: дальше запросы только навредят.
pub async fn sync_once(
    pool: &PgPool,
    source: &impl Source,
    limits: &Limits,
) -> Result<Report, SourceError> {
    let (chats, mut channels): (Vec<_>, Vec<_>) =
        source.channels().await?.into_iter().partition(|c| c.chat);
    if let Some(id) = limits.service_channel {
        channels.retain(|c| c.id != id);
        // Канал могли успеть собрать до того, как он стал служебным.
        sqlx::query("UPDATE channels SET hidden = true WHERE id = $1 AND NOT hidden")
            .bind(id)
            .execute(pool)
            .await
            .map_err(db)?;
    }
    let mut report = Report {
        channels: channels.len(),
        unread: channels.iter().map(|c| c.unread).sum(),
        ..Report::default()
    };

    for channel in &channels {
        let last_id = save_channel(pool, channel).await.map_err(db)?;
        if channel.latest_message_id <= last_id {
            continue;
        }
        let (after, limit) = match last_id {
            0 => {
                let unread = channel.unread.min(limits.first_time_max);
                (None, limits.first_time.max(unread))
            }
            id => (Some(id), limits.per_pass),
        };
        match source.posts(channel.id, after, limit).await {
            Ok(batch) => report.posts += save_batch(pool, channel, batch).await.map_err(db)?,
            Err(SourceError::Other(e)) => {
                tracing::warn!(channel = channel.title, "канал пропущен: {e:#}");
                report.failed += 1;
            }
            Err(stop) => return Err(stop),
        }
        tokio::time::sleep(limits.pause).await;
    }
    for chat in &chats {
        match sync_chat(pool, source, chat, limits).await {
            Ok(added) => report.messages += added,
            Err(SourceError::Other(e)) => {
                tracing::warn!(chat = chat.title, "чат пропущен: {e:#}");
                report.failed += 1;
            }
            Err(stop) => return Err(stop),
        }
    }
    if limits.mark_read {
        report.marked = mark_read(pool, source, &channels, limits).await?;
    }
    let ids: Vec<i64> = channels.iter().map(|c| c.id).collect();
    report.details = fill_details(pool, source, &ids, limits.details_pause).await?;
    mark_checked(pool, &channels).await.map_err(db)?;
    Ok(report)
}

/// Разрешает делать выжимки каналов, из которых собрано всё.
async fn mark_checked(pool: &PgPool, channels: &[Channel]) -> sqlx::Result<()> {
    let (ids, latest): (Vec<_>, Vec<_>) =
        channels.iter().map(|c| (c.id, c.latest_message_id)).unzip();
    sqlx::query(
        "UPDATE channels c SET checked_at = now()
         FROM unnest($1::bigint[], $2::int[]) AS n (id, latest)
         WHERE c.id = n.id AND c.last_message_id >= n.latest",
    )
    .bind(ids)
    .bind(latest)
    .execute(pool)
    .await?;
    Ok(())
}

/// Собирает сообщения чата. Отметка `checked_at` разрешает делать выжимку: она значит,
/// что к этому времени собрано всё.
async fn sync_chat(
    pool: &PgPool,
    source: &impl Source,
    chat: &Channel,
    limits: &Limits,
) -> Result<usize, SourceError> {
    let mut last_id = save_channel(pool, chat).await.map_err(db)?;
    let mut added = 0;
    while chat.latest_message_id > last_id {
        let after = (last_id > 0).then_some(last_id);
        let batch = source
            .messages(chat.id, after, limits.chat_per_pass)
            .await?;
        // Пустой ответ значит, что новые сообщения уже удалены: второй раз их не ищем.
        let seen = batch.last_seen_id.unwrap_or(chat.latest_message_id);
        added += save_messages(pool, chat.id, batch, seen)
            .await
            .map_err(db)?;
        if seen <= last_id {
            break;
        }
        last_id = seen;
        tokio::time::sleep(limits.pause).await;
    }
    // Новый чат сразу приходит выжимкой. Если её выключили, больше не включаем.
    sqlx::query(
        "UPDATE channels SET chat = true, summary_only = summary_only OR NOT chat,
                checked_at = now()
         WHERE id = $1",
    )
    .bind(chat.id)
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(added)
}

async fn save_messages(
    pool: &PgPool,
    chat_id: i64,
    batch: ChatBatch,
    seen: i32,
) -> sqlx::Result<usize> {
    let mut tx = pool.begin().await?;
    let mut added = 0;
    for message in &batch.messages {
        // Из нового чата берём только последние дни: старое обсуждение уже не новость.
        added += sqlx::query(
            "INSERT INTO chat_messages (chat_id, message_id, author, reply_to, posted_at, text)
             SELECT $1, $2, $3, $4, $5, $6 FROM channels
             WHERE id = $1 AND (last_message_id > 0 OR $5 > now() - interval '3 days')
             ON CONFLICT DO NOTHING",
        )
        .bind(chat_id)
        .bind(message.message_id)
        .bind(message.author)
        .bind(message.reply_to)
        .bind(message.posted_at)
        .bind(&message.text)
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
    }
    sqlx::query(
        "UPDATE channels SET last_message_id = GREATEST(last_message_id, $2) WHERE id = $1",
    )
    .bind(chat_id)
    .bind(seen)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(added)
}

/// Telegram отмечает канал прочитанным только целиком до какого-то сообщения. Поэтому
/// останавливаемся перед самым старым неразобранным постом: он останется непрочитанным.
async fn mark_read(
    pool: &PgPool,
    source: &impl Source,
    channels: &[Channel],
    limits: &Limits,
) -> Result<usize, SourceError> {
    let mut marked = 0;
    for channel in channels {
        // Если непрочитанных больше предела, часть из них мы не собирали и разобрать их нельзя.
        if channel.unread == 0 || channel.unread > limits.first_time_max {
            continue;
        }
        let until: i32 = sqlx::query_scalar(
            "SELECT LEAST(c.last_message_id,
                          -- Пересказанные посты разобраны, когда разобрана их карточка.
                          (SELECT min(COALESCE(p.summary_from, p.message_id)) - 1 FROM posts p
                           WHERE p.channel_id = c.id AND p.message_id > $2
                             AND (p.summary OR p.shown OR p.message_id > c.summarized_id)
                             AND NOT EXISTS (SELECT 1 FROM swipes s JOIN posts m ON m.id = s.post_id
                                             WHERE m.story = p.story)))
             FROM channels c WHERE c.id = $1",
        )
        .bind(channel.id)
        .bind(channel.read_until)
        .fetch_one(pool)
        .await
        .map_err(db)?;
        if until <= channel.read_until {
            continue;
        }
        match source.mark_read(channel.id, until).await {
            Ok(()) => marked += 1,
            Err(SourceError::Other(e)) => {
                tracing::warn!(
                    channel = channel.title,
                    "отметка о прочтении не прошла: {e:#}"
                );
            }
            Err(stop) => return Err(stop),
        }
        tokio::time::sleep(limits.pause).await;
    }
    Ok(marked)
}

/// После стольких неудач подряд ждём следующего обхода: скорее всего, пропала связь.
const MAX_FAILURES: usize = 5;

/// Загружает оформление и картинки постам, у которых их ещё нет, свежим первыми.
/// Так же получают оформление посты, собранные до появления этой возможности.
async fn fill_details(
    pool: &PgPool,
    source: &impl Source,
    channels: &[i64],
    pause: Duration,
) -> Result<usize, SourceError> {
    let posts: Vec<(i64, i64, i32, Option<i64>)> = sqlx::query_as(
        "SELECT id, channel_id, message_id, grouped_id FROM posts
         WHERE details_at IS NULL AND channel_id = ANY($1)
         ORDER BY posted_at DESC, id DESC",
    )
    .bind(channels)
    .fetch_all(pool)
    .await
    .map_err(db)?;

    let (mut done, mut failures) = (0, 0);
    for (id, channel_id, message_id, grouped_id) in posts {
        match source.details(channel_id, message_id, grouped_id).await {
            Ok(details) => {
                save_details(pool, id, details).await.map_err(db)?;
                done += 1;
                failures = 0;
            }
            Err(SourceError::Other(e)) => {
                tracing::warn!(post = id, "оформление не загружено: {e:#}");
                failures += 1;
                if failures == MAX_FAILURES {
                    break;
                }
            }
            Err(stop) => return Err(stop),
        }
        tokio::time::sleep(pause).await;
    }
    Ok(done)
}

async fn save_details(pool: &PgPool, id: i64, details: Option<Details>) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    match details {
        // Пост удалили из канала: оставляем то, что успели собрать.
        None => {
            sqlx::query("UPDATE posts SET details_at = now() WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        Some(details) => {
            sqlx::query(
                "UPDATE posts SET
                     text = $2, links = $3, layout = $4, details_at = now(),
                     -- «Вложение» без текста оказалось статьёй: теперь её видно целиком.
                     media = CASE WHEN media = 'other' AND text = '' AND $2 <> ''
                                  THEN NULL ELSE media END,
                     -- Автор исправил пост: метки надо пересчитать.
                     enriched_at = CASE WHEN text = $2 AND links = $3 THEN enriched_at END
                 WHERE id = $1",
            )
            .bind(id)
            .bind(&details.text)
            .bind(&details.links)
            .bind(Json(&details.layout))
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM pictures WHERE post_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            for (position, picture) in (0i32..).zip(&details.pictures) {
                sqlx::query(
                    "INSERT INTO pictures (post_id, position, width, height, video, bytes)
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(id)
                .bind(position)
                .bind(picture.width)
                .bind(picture.height)
                .bind(picture.video)
                .bind(&picture.bytes)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await
}

fn db(error: sqlx::Error) -> SourceError {
    SourceError::Other(anyhow::Error::from(error).context("ошибка базы"))
}

async fn save_channel(pool: &PgPool, channel: &Channel) -> sqlx::Result<i32> {
    sqlx::query_scalar(
        "INSERT INTO channels (id, title, username) VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET title = excluded.title, username = excluded.username
         RETURNING last_message_id",
    )
    .bind(channel.id)
    .bind(&channel.title)
    .bind(&channel.username)
    .fetch_one(pool)
    .await
}

/// Посты и отметка «прочитано до» пишутся вместе, поэтому после сбоя
/// ничего не теряется и не задваивается.
async fn save_batch(pool: &PgPool, channel: &Channel, batch: Batch) -> sqlx::Result<usize> {
    let mut tx = pool.begin().await?;
    let mut added = 0;
    for post in &batch.posts {
        // xmax = 0 только у новой строки; у части уже известного альбома — нет.
        let is_new: bool = sqlx::query_scalar(
            "INSERT INTO posts
                 (channel_id, message_id, grouped_id, posted_at, text, media, media_count, links)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (channel_id, grouped_id) DO UPDATE SET
                 text = CASE WHEN posts.text = '' THEN excluded.text ELSE posts.text END,
                 media = COALESCE(posts.media, excluded.media),
                 media_count = posts.media_count + excluded.media_count,
                 links = posts.links || excluded.links,
                 -- Подпись могла прийти только сейчас: метки надо пересчитать.
                 enriched_at = NULL,
                 details_at = NULL
             RETURNING xmax = 0",
        )
        .bind(channel.id)
        .bind(post.message_id)
        .bind(post.grouped_id)
        .bind(post.posted_at)
        .bind(&post.text)
        .bind(post.media.map(|m| m.as_str()))
        .bind(i32::from(post.media.is_some()))
        .bind(&post.links)
        .fetch_one(&mut *tx)
        .await?;
        added += usize::from(is_new);
    }
    // Пустой ответ значит, что новые сообщения уже удалены: второй раз их не ищем.
    let last_seen = batch.last_seen_id.unwrap_or(channel.latest_message_id);
    sqlx::query(
        "UPDATE channels SET last_message_id = GREATEST(last_message_id, $2) WHERE id = $1",
    )
    .bind(channel.id)
    .bind(last_seen)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(added)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use anyhow::anyhow;
    use chrono::DateTime;

    use super::*;
    use crate::source::{ChatMessage, Entity, Layout, MediaKind, Picture, Post};

    const LIMITS: Limits = Limits {
        first_time: 2,
        first_time_max: 4,
        per_pass: 3,
        chat_per_pass: 3,
        pause: Duration::ZERO,
        details_pause: Duration::ZERO,
        service_channel: None,
        mark_read: true,
    };

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn service_channel_is_neither_read_nor_shown(pool: PgPool) {
        let source = Fake::default().channel(1, [post(1)]).channel(2, [post(1)]);
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        sqlx::query("UPDATE posts SET enriched_at = now()")
            .execute(&pool)
            .await
            .unwrap();
        let shown = || feed_core::posts::feed(&pool, None, 10);
        assert_eq!(shown().await.unwrap().remaining, 2);

        source.reads.lock().unwrap().clear();
        let source = source.channel(2, [post(2)]);
        let limits = Limits {
            service_channel: Some(2),
            ..LIMITS
        };
        let report = sync_once(&pool, &source, &limits).await.unwrap();
        assert_eq!((report.channels, report.posts), (1, 0));
        assert!(source.reads.lock().unwrap().is_empty());
        let feed = shown().await.unwrap();
        assert_eq!((feed.posts.len(), feed.remaining), (1, 1));
    }

    #[derive(Default)]
    struct Fake {
        channels: Vec<Channel>,
        posts: Vec<(i64, Post)>,
        broken: HashSet<i64>,
        flood: HashSet<i64>,
        details: HashMap<i32, Details>,
        reads: Mutex<Vec<i64>>,
        marks: Mutex<Vec<(i64, i32)>>,
    }

    impl Fake {
        fn channel(mut self, id: i64, messages: impl IntoIterator<Item = Post>) -> Self {
            let posts: Vec<_> = messages.into_iter().map(|p| (id, p)).collect();
            self.channels.push(Channel {
                id,
                title: format!("Канал {id}"),
                username: None,
                latest_message_id: posts.last().map_or(0, |(_, p)| p.message_id),
                unread: 0,
                read_until: 0,
                chat: false,
            });
            self.posts.extend(posts);
            self
        }

        fn chat(mut self, id: i64, messages: impl IntoIterator<Item = Post>) -> Self {
            self = self.channel(id, messages);
            self.channels.last_mut().unwrap().chat = true;
            self
        }
    }

    impl Source for Fake {
        async fn channels(&self) -> Result<Vec<Channel>, SourceError> {
            Ok(self.channels.clone())
        }

        async fn posts(
            &self,
            channel_id: i64,
            after: Option<i32>,
            limit: usize,
        ) -> Result<Batch, SourceError> {
            self.reads.lock().unwrap().push(channel_id);
            if self.broken.contains(&channel_id) {
                return Err(anyhow!("нет доступа").into());
            }
            if self.flood.contains(&channel_id) {
                return Err(SourceError::Wait(Duration::from_secs(300)));
            }
            let all: Vec<Post> = self
                .posts
                .iter()
                .filter(|(id, p)| *id == channel_id && p.message_id > after.unwrap_or(0))
                .map(|(_, p)| p.clone())
                .collect();
            let posts = match after {
                Some(_) => all.into_iter().take(limit).collect(),
                None => all[all.len().saturating_sub(limit)..].to_vec(),
            };
            Ok(Batch {
                last_seen_id: posts.last().map(|p| p.message_id),
                posts,
            })
        }

        async fn messages(
            &self,
            chat_id: i64,
            after: Option<i32>,
            limit: usize,
        ) -> Result<ChatBatch, SourceError> {
            let batch = self.posts(chat_id, after, limit).await?;
            let messages = batch.posts.into_iter().map(|p| ChatMessage {
                message_id: p.message_id,
                author: Some(1),
                reply_to: None,
                posted_at: p.posted_at,
                text: p.text,
            });
            Ok(ChatBatch {
                messages: messages.collect(),
                last_seen_id: batch.last_seen_id,
            })
        }

        async fn details(
            &self,
            _channel_id: i64,
            message_id: i32,
            _grouped_id: Option<i64>,
        ) -> Result<Option<Details>, SourceError> {
            Ok(self.details.get(&message_id).cloned())
        }

        async fn mark_read(&self, channel_id: i64, until: i32) -> Result<(), SourceError> {
            self.marks.lock().unwrap().push((channel_id, until));
            Ok(())
        }
    }

    fn post(id: i32) -> Post {
        Post {
            message_id: id,
            grouped_id: None,
            posted_at: DateTime::from_timestamp(1_800_000_000 + i64::from(id), 0).unwrap(),
            text: format!("Пост {id}"),
            links: Vec::new(),
            media: None,
        }
    }

    fn photo(id: i32, album: i64, text: &str) -> Post {
        Post {
            grouped_id: Some(album),
            text: text.into(),
            media: Some(MediaKind::Photo),
            ..post(id)
        }
    }

    async fn message_ids(pool: &PgPool) -> Vec<i32> {
        sqlx::query_scalar("SELECT message_id FROM posts ORDER BY channel_id, message_id")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn takes_recent_posts_first_then_only_new_ones(pool: PgPool) {
        let source = Fake::default().channel(1, (1..=5).map(post));
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(report.posts, 2);
        assert_eq!(message_ids(&pool).await, [4, 5]);

        // Ничего нового: канал даже не читаем.
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(report.posts, 0);
        assert_eq!(source.reads.lock().unwrap().len(), 1);

        // Новых больше, чем берём за раз: второй обход забирает остаток.
        let source = Fake::default().channel(1, (1..=9).map(post));
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(message_ids(&pool).await, [4, 5, 6, 7, 8]);
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(message_ids(&pool).await, [4, 5, 6, 7, 8, 9]);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn new_channel_brings_all_unread_posts(pool: PgPool) {
        let mut source = Fake::default()
            .channel(1, (1..=9).map(post))
            .channel(2, (1..=9).map(post))
            .channel(3, (1..=9).map(post));
        source.channels[0].unread = 3;
        source.channels[1].unread = 1;
        source.channels[2].unread = 100;
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(message_ids(&pool).await, [7, 8, 9, 8, 9, 6, 7, 8, 9]);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn sorted_posts_become_read_in_telegram(pool: PgPool) {
        let mut source = Fake::default().channel(
            1,
            [
                post(5),
                post(6),
                photo(7, 70, ""),
                photo(8, 70, ""),
                post(10),
            ],
        );
        source.channels[0].read_until = 5;
        source.channels[0].unread = 4;
        let limits = Limits {
            first_time: 5,
            first_time_max: 5,
            ..LIMITS
        };
        let swipe = async |message_id: i32| {
            sqlx::query(
                "INSERT INTO swipes (post_id, verdict) SELECT id, 'read' FROM posts WHERE message_id = $1",
            )
            .bind(message_id)
            .execute(&pool)
            .await
            .unwrap();
        };
        let pass = async |source: &Fake, limits: &Limits| {
            sync_once(&pool, source, limits).await.unwrap();
            std::mem::take(&mut *source.marks.lock().unwrap())
        };

        // Ничего не разобрано. Пятый пост прочитан в самом Telegram и не мешает.
        assert_eq!(pass(&source, &limits).await, []);
        // Разобран свежий пост, а старые ждут: отметка их не перепрыгивает.
        swipe(10).await;
        assert_eq!(pass(&source, &limits).await, []);
        swipe(6).await;
        assert_eq!(pass(&source, &limits).await, [(1, 6)]);
        source.channels[0].read_until = 6;
        // Альбом закрывается целиком, вместе со всем, что разобрано после него.
        swipe(7).await;
        let off = Limits {
            mark_read: false,
            ..limits
        };
        assert_eq!(pass(&source, &off).await, []);
        source.channels[0].unread = 6;
        assert_eq!(pass(&source, &limits).await, [], "собрано не всё");
        source.channels[0].unread = 3;
        assert_eq!(pass(&source, &limits).await, [(1, 10)]);
        source.channels[0].read_until = 10;
        source.channels[0].unread = 0;
        assert_eq!(pass(&source, &limits).await, []);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn summarized_posts_become_read_with_their_card(pool: PgPool) {
        let mut source = Fake::default().channel(1, (1..=4).map(post));
        source.channels[0].unread = 4;
        let marks = async |source: &Fake| {
            sync_once(&pool, source, &LIMITS).await.unwrap();
            std::mem::take(&mut *source.marks.lock().unwrap())
        };
        assert_eq!(marks(&source).await, []);
        // Посты 2 и 3 пересказаны, пост 1 разобран раньше, пост 4 ждёт следующей выжимки.
        sqlx::raw_sql(
            "UPDATE channels SET summary_only = true, summarized_id = 3;
             INSERT INTO posts (channel_id, message_id, posted_at, text, summary, summary_from)
             VALUES (1, 3, now(), 'Выжимка', true, 2)",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(marks(&source).await, [(1, 1)], "карточку ещё не прочли");
        sqlx::query(
            "INSERT INTO swipes (post_id, verdict) SELECT id, 'read' FROM posts WHERE summary",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(marks(&source).await, [(1, 3)]);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn summaries_wait_until_all_posts_are_collected(pool: PgPool) {
        let checked = async || -> bool {
            sqlx::query_scalar("SELECT checked_at IS NOT NULL FROM channels")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        let source = Fake::default().channel(1, [post(1)]);
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert!(checked().await);
        sqlx::query("UPDATE channels SET checked_at = NULL")
            .execute(&pool)
            .await
            .unwrap();
        let source = Fake::default().channel(1, (1..=6).map(post));
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert!(!checked().await, "за один обход поместились не все");
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert!(checked().await);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn album_is_one_post_even_across_passes(pool: PgPool) {
        let mut messages = vec![post(1), post(2)];
        let source = Fake::default().channel(1, messages.clone());
        sync_once(&pool, &source, &LIMITS).await.unwrap();

        // Три за обход: альбом 4–6 разрывается между двумя обходами.
        messages.extend([
            post(3),
            photo(4, 77, ""),
            photo(5, 77, "Подпись"),
            photo(6, 77, ""),
        ]);
        let source = Fake::default().channel(1, messages);
        let first = sync_once(&pool, &source, &LIMITS).await.unwrap();
        let second = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!((first.posts, second.posts), (2, 0));

        let album: (i32, String, i32) =
            sqlx::query_as("SELECT message_id, text, media_count FROM posts WHERE grouped_id = 77")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(album, (4, "Подпись".into(), 3));
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn posts_get_layout_and_pictures_once(pool: PgPool) {
        let mut source = Fake::default().channel(1, [post(1), post(2)]);
        let picture = |byte| Picture {
            width: 800,
            height: 600,
            video: false,
            bytes: vec![byte; 10],
        };
        let details = Details {
            text: "Исправленный пост".into(),
            layout: Layout {
                entities: vec![Entity {
                    kind: "bold",
                    offset: 0,
                    length: 5,
                    url: None,
                }],
                ..Layout::default()
            },
            pictures: vec![picture(1), picture(2)],
            ..Details::default()
        };
        source.details.insert(2, details);
        let first = sync_once(&pool, &source, &LIMITS).await.unwrap();
        let second = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!((first.details, second.details), (2, 0));

        let rows: Vec<(String, serde_json::Value, i64)> = sqlx::query_as(
            "SELECT text, layout, (SELECT count(*) FROM pictures WHERE post_id = p.id)
             FROM posts p ORDER BY message_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        // Первый пост в канале уже удалён: сохраняем то, что собрали.
        assert_eq!((rows[0].0.as_str(), rows[0].2), ("Пост 1", 0));
        assert_eq!((rows[1].0.as_str(), rows[1].2), ("Исправленный пост", 2));
        assert_eq!(rows[1].1["entities"][0]["kind"], "bold");
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn chat_messages_are_kept_apart_from_the_feed(pool: PgPool) {
        let recent = |id| Post {
            posted_at: chrono::Utc::now(),
            ..post(id)
        };
        let old = Post {
            posted_at: chrono::Utc::now() - chrono::TimeDelta::days(5),
            ..post(1)
        };
        let source = Fake::default()
            .channel(1, [post(1)])
            .chat(2, [old, recent(2), recent(3)]);
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!((report.channels, report.posts, report.messages), (1, 1, 2));

        // Дальше догоняем чат до конца, даже если за раз всё не помещается.
        let source = Fake::default().chat(2, (1..=11).map(recent));
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!(report.messages, 8);
        let ready: bool = sqlx::query_scalar(
            "SELECT chat AND checked_at IS NOT NULL AND last_message_id = 11
             FROM channels WHERE id = 2",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(ready);
        assert!(source.marks.lock().unwrap().is_empty());

        // Новый чат приходит выжимкой, а выключенную выжимку сборщик сам не включает.
        let on = async || -> bool {
            sqlx::query_scalar("SELECT summary_only FROM channels WHERE id = 2")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        assert!(on().await);
        sqlx::query("UPDATE channels SET summary_only = false")
            .execute(&pool)
            .await
            .unwrap();
        sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert!(!on().await);
        let posts: i64 = sqlx::query_scalar("SELECT count(*) FROM posts WHERE channel_id = 2")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(posts, 0);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn broken_channel_does_not_stop_others(pool: PgPool) {
        let mut source = Fake::default().channel(1, [post(1)]).channel(2, [post(2)]);
        source.broken.insert(1);
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!((report.failed, report.posts), (1, 1));

        // Канал починился — его посты не потеряны.
        source.broken.clear();
        let report = sync_once(&pool, &source, &LIMITS).await.unwrap();
        assert_eq!((report.failed, report.posts), (0, 1));
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn flood_wait_stops_the_pass(pool: PgPool) {
        let mut source = Fake::default().channel(1, [post(1)]).channel(2, [post(2)]);
        source.flood.insert(1);
        let result = sync_once(&pool, &source, &LIMITS).await;
        assert!(matches!(result, Err(SourceError::Wait(d)) if d.as_secs() == 300));
        assert_eq!(*source.reads.lock().unwrap(), [1]);
    }
}
