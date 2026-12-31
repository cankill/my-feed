//! Лента, свайпы и списки разобранного. Общее для браузера и телефона.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Jsonb;
use sqlx::{FromRow, PgPool};

#[derive(FromRow)]
struct Row {
    id: i64,
    channel_id: i64,
    title: String,
    username: Option<String>,
    message_id: i32,
    posted_at: DateTime<Utc>,
    text: String,
    media: Option<String>,
    media_count: i32,
    reason: Option<String>,
    ad_signs: Vec<String>,
    story: i64,
    layout: serde_json::Value,
    pictures: Jsonb<Vec<Picture>>,
    translation: Option<serde_json::Value>,
    copies: Jsonb<Vec<CopyRow>>,
    summary: bool,
    summary_only: bool,
}

#[derive(Deserialize)]
struct CopyRow {
    channel_id: i64,
    title: String,
    username: Option<String>,
    message_id: i32,
}

/// Фото или обложка видео. Сама картинка загружается отдельно.
#[derive(Clone, Serialize, Deserialize)]
pub struct Picture {
    pub id: i64,
    width: i32,
    height: i32,
    video: bool,
}

/// Та же новость в другом канале.
#[derive(Serialize)]
pub struct Copy {
    channel: String,
    url: String,
}

#[derive(Serialize)]
pub struct Post {
    id: i64,
    channel_id: i64,
    channel: String,
    url: String,
    posted_at: DateTime<Utc>,
    text: String,
    media: Option<String>,
    media_count: i32,
    reason: Option<String>,
    ad_signs: Vec<String>,
    /// Общий номер у всех постов об одной новости.
    story: i64,
    /// Оформление автора в том виде, в каком его сохранил сборщик.
    layout: serde_json::Value,
    pub pictures: Vec<Picture>,
    /// Перевод на русский, если пост иностранный и уже переведён.
    translation: Option<serde_json::Value>,
    copies: Vec<Copy>,
    /// Это карточка с выжимкой, а не пост автора.
    summary: bool,
    /// Канал сейчас приходит только выжимкой.
    summary_only: bool,
}

impl From<Row> for Post {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            url: crate::post_url(row.channel_id, row.username.as_deref(), row.message_id),
            channel_id: row.channel_id,
            channel: row.title,
            posted_at: row.posted_at,
            text: row.text,
            media: row.media,
            media_count: row.media_count,
            reason: row.reason,
            ad_signs: row.ad_signs,
            story: row.story,
            layout: row.layout,
            pictures: row.pictures.0,
            translation: row.translation,
            copies: row
                .copies
                .0
                .into_iter()
                .map(|c| Copy {
                    url: crate::post_url(c.channel_id, c.username.as_deref(), c.message_id),
                    channel: c.title,
                })
                .collect(),
            summary: row.summary,
            summary_only: row.summary_only,
        }
    }
}

fn to_posts(rows: Vec<Row>) -> Vec<Post> {
    rows.into_iter().map(Post::from).collect()
}

#[derive(Serialize)]
pub struct Feed {
    pub posts: Vec<Post>,
    /// Сколько всего постов ещё не разобрано.
    pub remaining: i64,
}

/// Поля карточки. `p` — пост, `c` — его канал.
macro_rules! select_post {
    ($reason:literal, $rest:literal) => {
        concat!(
            "SELECT p.id, p.channel_id, c.title, c.username, p.message_id, p.posted_at, p.text,
                    p.media, p.media_count, p.ad_signs, p.story, p.layout,
                    p.summary, c.summary_only,
                    CASE WHEN p.translated_from = md5(p.text || p.layout::text)
                         THEN p.translation END AS translation, ",
            $reason,
            " AS reason,
                    (SELECT COALESCE(json_agg(json_build_object(
                                'id', i.id, 'width', i.width,
                                'height', i.height, 'video', i.video)
                                ORDER BY i.position), '[]')
                     FROM pictures i WHERE i.post_id = p.id) AS pictures,
                    (SELECT COALESCE(json_agg(json_build_object(
                                'channel_id', o.channel_id, 'title', oc.title,
                                'username', oc.username, 'message_id', o.message_id)
                                ORDER BY o.posted_at, o.id), '[]')
                     FROM posts o JOIN channels oc ON oc.id = o.channel_id
                     WHERE o.story = p.story AND o.id <> p.id) AS copies ",
            $rest
        )
    };
}

/// Неразобранные новости, свежие первыми. Новость показываем один раз, самым ранним постом.
/// Свайп любого из её постов закрывает новость целиком, вместе с будущими повторами.
///
/// Новый пост ждёт проверки на рекламу. Если проверка не работает, через две минуты он
/// покажется и без неё.
pub async fn feed(pool: &PgPool, after: Option<i64>, limit: i64) -> sqlx::Result<Feed> {
    let rows: Vec<Row> = sqlx::query_as(select_post!(
        "NULL",
        "FROM posts p JOIN channels c ON c.id = p.channel_id
         WHERE in_feed(p, c)
           AND NOT EXISTS (SELECT 1 FROM posts e JOIN channels ec ON ec.id = e.channel_id
                           WHERE e.story = p.story AND in_feed(e, ec)
                             AND (e.posted_at, e.id) < (p.posted_at, p.id))
           AND (p.enriched_at IS NOT NULL OR p.collected_at < now() - interval '2 minutes')
           AND NOT EXISTS (SELECT 1 FROM swipes s JOIN posts m ON m.id = s.post_id
                           WHERE m.story = p.story)
           AND ($1::bigint IS NULL
                OR (p.posted_at, p.id) < (SELECT posted_at, id FROM posts WHERE id = $1))
         ORDER BY p.posted_at DESC, p.id DESC
         LIMIT $2"
    ))
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let remaining = sqlx::query_scalar(
        "SELECT count(DISTINCT p.story) FROM posts p JOIN channels c ON c.id = p.channel_id
         WHERE in_feed(p, c)
           AND (p.enriched_at IS NOT NULL OR p.collected_at < now() - interval '2 minutes')
           AND NOT EXISTS (SELECT 1 FROM swipes s JOIN posts m ON m.id = s.post_id
                           WHERE m.story = p.story)",
    )
    .fetch_one(pool)
    .await?;
    Ok(Feed {
        posts: to_posts(rows),
        remaining,
    })
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Like,
    Trash,
    /// Просто прочитано: для обучения такой пост ничего не значит.
    Read,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Like => "like",
            Self::Trash => "trash",
            Self::Read => "read",
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Ad,
    /// Тема надоела: больше не показывать похожее.
    Exclude,
    OffTopic,
    Seen,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ad => "ad",
            Self::Exclude => "exclude",
            Self::OffTopic => "off_topic",
            Self::Seen => "seen",
        }
    }
}

/// Повторный свайп заменяет прежний: так же позже добавляется причина.
///
/// Возвращает `false`, если такого поста нет.
pub async fn swipe(
    pool: &PgPool,
    id: i64,
    verdict: Verdict,
    reason: Option<Reason>,
) -> sqlx::Result<bool> {
    let saved = sqlx::query(
        "INSERT INTO swipes (post_id, verdict, reason)
         SELECT id, $2, $3 FROM posts WHERE id = $1
         ON CONFLICT (post_id) DO UPDATE
             SET verdict = excluded.verdict, reason = excluded.reason, swiped_at = now(),
                 auto = false",
    )
    .bind(id)
    .bind(verdict.as_str())
    .bind(reason.map(Reason::as_str))
    .execute(pool)
    .await?;
    Ok(saved.rows_affected() > 0)
}

/// Возвращает новость в ленту, даже если до склейки разобрали несколько её постов.
/// Рекламой программа её больше не сочтёт, а в выжимку вместо ленты не уберёт.
pub async fn undo(pool: &PgPool, id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "WITH story AS (
             SELECT m.id FROM posts p JOIN posts m ON m.story = p.story WHERE p.id = $1
         ), kept AS (
             UPDATE posts SET returned = true, shown = true WHERE id IN (SELECT id FROM story)
         )
         DELETE FROM swipes WHERE post_id IN (SELECT id FROM story)",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Переводит канал этого поста на выжимки или обратно. Неразобранные посты уходят из ленты
/// в ближайшую выжимку, а при выключении возвращаются, если их ещё не пересказали.
///
/// Возвращает `false`, если такого поста нет.
pub async fn set_summary_only(pool: &PgPool, id: i64, on: bool) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    // Первая выжимка придёт в следующий срок: до него случайное нажатие можно отменить.
    let channel: Option<i64> = sqlx::query_scalar(
        "UPDATE channels SET summary_only = $2,
                summary_slot = CASE WHEN $2 AND NOT summary_only THEN now() ELSE summary_slot END
         WHERE id = (SELECT channel_id FROM posts WHERE id = $1) RETURNING id",
    )
    .bind(id)
    .bind(on)
    .fetch_optional(&mut *tx)
    .await?;
    if on {
        sqlx::query("UPDATE posts SET shown = false WHERE channel_id = $1 AND shown")
            .bind(channel)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(channel.is_some())
}

/// Посты с этим решением, последние решения первыми.
pub async fn swiped(
    pool: &PgPool,
    verdict: Verdict,
    after: Option<i64>,
    limit: i64,
) -> sqlx::Result<Vec<Post>> {
    let rows: Vec<Row> = sqlx::query_as(select_post!(
        "s.reason",
        "FROM swipes s
         JOIN posts p ON p.id = s.post_id
         JOIN channels c ON c.id = p.channel_id
         WHERE s.verdict = $1
           AND ($2::bigint IS NULL
                OR (s.swiped_at, s.post_id) <
                   (SELECT swiped_at, post_id FROM swipes WHERE post_id = $2))
         ORDER BY s.swiped_at DESC, s.post_id DESC
         LIMIT $3"
    ))
    .bind(verdict.as_str())
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(to_posts(rows))
}

pub async fn picture(pool: &PgPool, id: i64) -> sqlx::Result<Option<Vec<u8>>> {
    sqlx::query_scalar("SELECT bytes FROM pictures WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}
