//! Обмен с телефоном двумя файлами:
//!
//! - `feed.bin` закреплён в закрытом канале, пишет его только компьютер
//!   (рядом лежат картинки, см. `packs`);
//! - `swipes.bin` закреплён в чате с ботом, пишет его только телефон.

use std::collections::HashSet;

use feed_core::posts::{self, Post, Reason, Verdict};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::bot::Bot;
use crate::crypt::Crypt;
use crate::packs::{Pack, Packs};

pub const FEED: &str = "feed.bin";
pub const SWIPES: &str = "swipes.bin";
/// Столько неразобранных постов телефон держит без связи с компьютером.
const POSTS: i64 = 200;
const SWIPED: i64 = 50;
const APPLIED: i64 = 1000;

#[derive(Serialize)]
struct Snapshot {
    posts: Vec<Post>,
    remaining: i64,
    like: Vec<Post>,
    trash: Vec<Post>,
    read: Vec<Post>,
    /// В каком файле какие картинки.
    packs: Vec<Pack>,
    /// Решения телефона, которые уже в базе: повторно присылать их не нужно.
    applied: Vec<String>,
}

#[derive(Deserialize)]
struct Action {
    key: String,
    at: i64,
    id: i64,
    /// `None` — отмена.
    verdict: Option<Verdict>,
    reason: Option<Reason>,
    /// Вместо решения о посте: включить или выключить саммари его канала.
    summary: Option<bool>,
}

pub struct Phone {
    pub pool: PgPool,
    pub bot: Bot,
    pub crypt: Crypt,
    place: String,
    pub channel: i64,
    pub owner: i64,
    seen_swipes: Option<String>,
    sent_feed: Option<Vec<u8>>,
}

impl Phone {
    pub fn new(
        pool: PgPool,
        bot: Bot,
        crypt: Crypt,
        place: String,
        channel: i64,
        owner: i64,
    ) -> Self {
        Self {
            pool,
            bot,
            crypt,
            place,
            channel,
            owner,
            seen_swipes: None,
            sent_feed: None,
        }
    }

    /// Забирает решения с телефона. Возвращает, сколько из них новых.
    pub async fn pull(&mut self) -> anyhow::Result<usize> {
        let Some(file) = self.bot.pinned(self.owner, SWIPES).await? else {
            return Ok(0);
        };
        if self.seen_swipes.as_ref() == Some(&file.version) {
            return Ok(0);
        }
        let bytes = self.bot.download(&file).await?;
        let mut actions: Vec<Action> = serde_json::from_slice(&self.crypt.open(SWIPES, &bytes)?)?;
        actions.sort_by_key(|a| a.at);

        let keys: Vec<&str> = actions.iter().map(|a| a.key.as_str()).collect();
        let known: Vec<String> =
            sqlx::query_scalar("SELECT key FROM phone_actions WHERE key = ANY($1)")
                .bind(keys)
                .fetch_all(&self.pool)
                .await?;
        let known: HashSet<String> = known.into_iter().collect();
        let mut added = 0;
        for action in actions.iter().filter(|a| !known.contains(&a.key)) {
            // Сначала само решение, потом отметка: после сбоя повторим, а не потеряем.
            match (action.summary, action.verdict) {
                (Some(on), _) => {
                    posts::set_summary_only(&self.pool, action.id, on).await?;
                }
                (None, Some(verdict)) => {
                    let reason = match verdict {
                        Verdict::Trash => action.reason,
                        Verdict::Like | Verdict::Read => None,
                    };
                    posts::swipe(&self.pool, action.id, verdict, reason).await?;
                }
                (None, None) => posts::undo(&self.pool, action.id).await?,
            }
            sqlx::query("INSERT INTO phone_actions (key) VALUES ($1) ON CONFLICT DO NOTHING")
                .bind(&action.key)
                .execute(&self.pool)
                .await?;
            added += 1;
        }
        self.seen_swipes = Some(file.version);
        Ok(added)
    }

    /// Выкладывает ленту, если она изменилась. Возвращает, пришлось ли выкладывать.
    pub async fn push(&mut self) -> anyhow::Result<bool> {
        let feed = posts::feed(&self.pool, None, POSTS).await?;
        let swiped = |verdict| posts::swiped(&self.pool, verdict, None, SWIPED);
        let (like, trash, read) = (
            swiped(Verdict::Like).await?,
            swiped(Verdict::Trash).await?,
            swiped(Verdict::Read).await?,
        );
        let pictures: Vec<i64> = [&feed.posts, &like, &read, &trash]
            .into_iter()
            .flatten()
            .flat_map(|post| post.pictures.iter().map(|p| p.id))
            .collect();
        let packs = Packs {
            pool: &self.pool,
            bot: &self.bot,
            crypt: &self.crypt,
            channel: self.channel,
            place: &self.place,
        };
        // Картинки не выложились — лента всё равно должна обновиться.
        let uploaded = packs.upload(&pictures).await;
        let packs = packs.having(&pictures).await?;
        let snapshot = Snapshot {
            posts: feed.posts,
            remaining: feed.remaining,
            like,
            trash,
            read,
            packs,
            applied: sqlx::query_scalar(
                "SELECT key FROM phone_actions ORDER BY applied_at DESC, key LIMIT $1",
            )
            .bind(APPLIED)
            .fetch_all(&self.pool)
            .await?,
        };
        let plain = serde_json::to_vec(&snapshot)?;
        let changed = self.sent_feed.as_ref() != Some(&plain);
        if changed {
            let sealed = self.crypt.seal(FEED, &plain)?;
            self.bot.put(self.channel, FEED, sealed).await?;
            self.sent_feed = Some(plain);
        }
        uploaded.map(|()| changed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::fake::Fake;
    use crate::packs::PICTURES;

    const OWNER: i64 = 42;
    const CHANNEL: i64 = -1005;

    async fn phone(pool: &PgPool, base: &str) -> Phone {
        Phone::new(
            pool.clone(),
            Bot::new(base, "1:test").unwrap(),
            Crypt::new(&"0a".repeat(32)).unwrap(),
            "place".into(),
            CHANNEL,
            OWNER,
        )
    }

    async fn seed(pool: &PgPool) {
        sqlx::raw_sql(
            "INSERT INTO channels (id, title) VALUES (5, 'Канал');
             INSERT INTO posts (channel_id, message_id, posted_at, text, enriched_at)
             SELECT 5, i, to_timestamp(1800000000 + i), 'Пост ' || i, now() FROM generate_series(1, 3) i",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    async fn published(phone: &Phone) -> Value {
        let file = phone.bot.pinned(CHANNEL, FEED).await.unwrap().unwrap();
        let bytes = phone.bot.download(&file).await.unwrap();
        serde_json::from_slice(&phone.crypt.open(FEED, &bytes).unwrap()).unwrap()
    }

    async fn from_phone(phone: &Phone, actions: Value) {
        let sealed = phone
            .crypt
            .seal(SWIPES, actions.to_string().as_bytes())
            .unwrap();
        phone.bot.put(OWNER, SWIPES, sealed).await.unwrap();
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn feed_goes_out_and_swipes_come_back(pool: PgPool) {
        seed(&pool).await;
        let fake = Fake::start().await;
        let mut phone = phone(&pool, &fake.base).await;

        assert_eq!(phone.pull().await.unwrap(), 0);
        assert!(phone.push().await.unwrap());
        assert!(!phone.push().await.unwrap(), "ничего не изменилось");
        assert_eq!(published(&phone).await["remaining"], 3);

        let trash = json!({"key": "a", "at": 1, "id": 3, "verdict": "trash", "reason": "exclude"});
        let like = json!({"key": "b", "at": 2, "id": 2, "verdict": "like"});
        from_phone(&phone, json!([like, trash])).await;
        assert_eq!(phone.pull().await.unwrap(), 2);
        assert_eq!(phone.pull().await.unwrap(), 0);
        assert!(phone.push().await.unwrap());

        let feed = published(&phone).await;
        assert_eq!(feed["remaining"], 1);
        assert_eq!(feed["trash"][0]["reason"], "exclude");
        assert_eq!(feed["like"][0]["id"], 2);
        assert_eq!(feed["applied"].as_array().unwrap().len(), 2);

        let read = json!({"key": "r", "at": 3, "id": 1, "verdict": "read"});
        from_phone(&phone, json!([read])).await;
        assert_eq!(phone.pull().await.unwrap(), 1);
        phone.push().await.unwrap();
        let feed = published(&phone).await;
        assert_eq!(feed["remaining"], 0);
        assert_eq!(feed["trash"].as_array().unwrap().len(), 1);
        assert_eq!(feed["like"].as_array().unwrap().len(), 1);
        assert_eq!(feed["read"][0]["id"], 1);

        // Телефон прислал старые решения вместе с отменой: старые второй раз не применяем.
        let undo = json!({"key": "c", "at": 4, "id": 3, "verdict": null});
        from_phone(&phone, json!([trash, like, undo])).await;
        assert_eq!(phone.pull().await.unwrap(), 1);
        phone.push().await.unwrap();
        assert_eq!(published(&phone).await["remaining"], 1);

        let summary = json!({"key": "s", "at": 5, "id": 3, "verdict": null, "summary": true});
        from_phone(&phone, json!([summary])).await;
        assert_eq!(phone.pull().await.unwrap(), 1);
        phone.push().await.unwrap();
        // Пост 3 вернули в ленту раньше, чем включили саммари: он уходит вместе с каналом.
        let feed = published(&phone).await;
        assert_eq!(
            (&feed["remaining"], &feed["posts"]),
            (&json!(0), &json!([]))
        );
        assert_eq!(feed["read"][0]["summary_only"], true);

        assert_eq!(fake.sent(), 2, "файлы меняются на месте, чат не засоряется");
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn deleted_message_is_replaced_and_foreign_file_is_refused(pool: PgPool) {
        seed(&pool).await;
        let fake = Fake::start().await;
        let mut phone = phone(&pool, &fake.base).await;
        phone.push().await.unwrap();
        fake.break_edits();
        sqlx::raw_sql("INSERT INTO swipes (post_id, verdict) VALUES (1, 'like')")
            .execute(&pool)
            .await
            .unwrap();
        phone.push().await.unwrap();
        assert_eq!(published(&phone).await["remaining"], 2);

        phone.bot.put(OWNER, SWIPES, vec![0; 64]).await.unwrap();
        assert!(phone.pull().await.is_err());
    }

    /// Содержимое всех пачек: номер картинки и её первый байт.
    async fn pictures_on_phone(phone: &Phone, feed: &Value) -> Vec<(i64, u8)> {
        let mut found = Vec::new();
        for pack in feed["packs"].as_array().unwrap() {
            let file_id = pack["file_id"].as_str().unwrap();
            let bytes = phone.bot.download_by_id(file_id).await.unwrap();
            let file = phone.crypt.open(PICTURES, &bytes).unwrap();
            let (size, rest) = file.split_first_chunk::<4>().unwrap();
            let (header, mut rest) = rest.split_at(u32::from_le_bytes(*size) as usize);
            let header: Vec<(i64, usize)> = serde_json::from_slice(header).unwrap();
            assert_eq!(
                json!(header.iter().map(|h| h.0).collect::<Vec<_>>()),
                pack["pictures"]
            );
            for (id, len) in header {
                let (picture, tail) = rest.split_at(len);
                found.push((id, picture[0]));
                rest = tail;
            }
            assert!(rest.is_empty());
        }
        found.sort_unstable();
        found
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn pictures_travel_in_packs_and_old_packs_are_reused(pool: PgPool) {
        seed(&pool).await;
        // По мегабайту: в пачку помещаются две картинки.
        let add = "INSERT INTO pictures (post_id, position, width, height, video, bytes)
                   SELECT id, 0, 800, 600, false,
                          set_byte(convert_to(repeat('x', 1000000), 'UTF8'), 0, id::int)
                   FROM posts WHERE id = ANY($1)";
        sqlx::query(add)
            .bind(vec![1i64, 2, 3])
            .execute(&pool)
            .await
            .unwrap();
        let fake = Fake::start().await;
        let mut phone = phone(&pool, &fake.base).await;
        phone.push().await.unwrap();
        let feed = published(&phone).await;
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM pictures ORDER BY post_id")
            .fetch_all(&pool)
            .await
            .unwrap();
        let expected: Vec<(i64, u8)> = ids.iter().copied().zip(1..).collect();
        assert_eq!(pictures_on_phone(&phone, &feed).await, expected);
        assert_eq!(fake.sent(), 3, "две пачки и лента");
        assert!(!phone.push().await.unwrap());

        // Пост с картинкой больше не нужен: место его пачки занимает новая.
        sqlx::raw_sql(
            "DELETE FROM posts WHERE id = 1;
             INSERT INTO posts (channel_id, message_id, posted_at, text, enriched_at)
             VALUES (5, 9, now(), 'Новый', now())",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(add)
            .bind(vec![4i64])
            .execute(&pool)
            .await
            .unwrap();
        phone.push().await.unwrap();
        let feed = published(&phone).await;
        assert_eq!(pictures_on_phone(&phone, &feed).await.len(), 3);
        assert_eq!(fake.sent(), 3, "новых сообщений в канале нет");
    }

    #[tokio::test]
    async fn token_never_reaches_error_text() {
        let bot = Bot::new("http://127.0.0.1:1", "123:secret").unwrap();
        let error = format!(
            "{:?}",
            anyhow::Error::from(bot.username().await.unwrap_err())
        );
        assert!(!error.contains("secret"), "{error}");
    }
}
