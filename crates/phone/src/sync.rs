//! Обмен с телефоном двумя файлами:
//!
//! - `feed.bin` закреплён в закрытом канале, пишет его только компьютер;
//! - `swipes.bin` закреплён в чате с ботом, пишет его только телефон.

use std::collections::HashSet;

use feed_core::posts::{self, Post, Reason, Verdict};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::bot::Bot;
use crate::crypt::Crypt;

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
}

pub struct Phone {
    pub pool: PgPool,
    pub bot: Bot,
    pub crypt: Crypt,
    pub channel: i64,
    pub owner: i64,
    seen_swipes: Option<String>,
    sent_feed: Option<Vec<u8>>,
}

impl Phone {
    pub fn new(pool: PgPool, bot: Bot, crypt: Crypt, channel: i64, owner: i64) -> Self {
        Self {
            pool,
            bot,
            crypt,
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
            match action.verdict {
                Some(verdict) => {
                    let reason = match verdict {
                        Verdict::Trash => action.reason,
                        Verdict::Like | Verdict::Read => None,
                    };
                    posts::swipe(&self.pool, action.id, verdict, reason).await?;
                }
                None => posts::undo(&self.pool, action.id).await?,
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
        let snapshot = Snapshot {
            posts: feed.posts,
            remaining: feed.remaining,
            like: posts::swiped(&self.pool, Verdict::Like, None, SWIPED).await?,
            trash: posts::swiped(&self.pool, Verdict::Trash, None, SWIPED).await?,
            applied: sqlx::query_scalar(
                "SELECT key FROM phone_actions ORDER BY applied_at DESC, key LIMIT $1",
            )
            .bind(APPLIED)
            .fetch_all(&self.pool)
            .await?,
        };
        let plain = serde_json::to_vec(&snapshot)?;
        if self.sent_feed.as_ref() == Some(&plain) {
            return Ok(false);
        }
        let sealed = self.crypt.seal(FEED, &plain)?;
        self.bot.put(self.channel, FEED, sealed).await?;
        self.sent_feed = Some(plain);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::fake::Fake;

    const OWNER: i64 = 42;
    const CHANNEL: i64 = -1005;

    async fn phone(pool: &PgPool, base: &str) -> Phone {
        Phone::new(
            pool.clone(),
            Bot::new(base, "1:test").unwrap(),
            Crypt::new(&"0a".repeat(32)).unwrap(),
            CHANNEL,
            OWNER,
        )
    }

    async fn seed(pool: &PgPool) {
        sqlx::raw_sql(
            "INSERT INTO channels (id, title) VALUES (5, 'Канал');
             INSERT INTO posts (channel_id, message_id, posted_at, text)
             SELECT 5, i, to_timestamp(1800000000 + i), 'Пост ' || i FROM generate_series(1, 3) i",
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

        // Телефон прислал старые решения вместе с отменой: старые второй раз не применяем.
        let undo = json!({"key": "c", "at": 4, "id": 3, "verdict": null});
        from_phone(&phone, json!([trash, like, undo])).await;
        assert_eq!(phone.pull().await.unwrap(), 1);
        phone.push().await.unwrap();
        assert_eq!(published(&phone).await["remaining"], 1);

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
