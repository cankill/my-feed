//! Обработка новых постов: признаки рекламы и связь с уже известными новостями.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::ads;
use crate::stories::{self, Doc, WINDOW};

const BATCH: i64 = 500;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub posts: usize,
    pub ads: usize,
    pub repeats: usize,
}

#[derive(sqlx::FromRow)]
struct New {
    id: i64,
    posted_at: DateTime<Utc>,
    text: String,
    links: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    channel_id: i64,
    posted_at: DateTime<Utc>,
    text: String,
    story_id: Option<i64>,
    settled: bool,
}

/// Обрабатывает одну порцию. `posts == 0` значит, что новых постов нет.
pub async fn enrich_batch(pool: &PgPool) -> sqlx::Result<Report> {
    let mut tx = pool.begin().await?;
    // FOR UPDATE: пока считаем, сборщик не допишет подпись к альбому незаметно для нас.
    let new: Vec<New> = sqlx::query_as(
        "SELECT id, posted_at, text, links FROM posts
         WHERE enriched_at IS NULL ORDER BY posted_at, id LIMIT $1 FOR UPDATE",
    )
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    let (Some(first), Some(last)) = (new.first(), new.last()) else {
        return Ok(Report::default());
    };
    let ids: Vec<i64> = new.iter().map(|p| p.id).collect();

    let context: Vec<Row> = sqlx::query_as(
        "SELECT p.id, p.channel_id, p.posted_at, p.text, p.story_id,
                p.id <> ALL($3) OR p.story_id IS NOT NULL
                    OR EXISTS (SELECT 1 FROM posts c WHERE c.story_id = p.id) AS settled
         FROM posts p
         WHERE p.posted_at BETWEEN $1 AND $2
           AND (p.enriched_at IS NOT NULL OR p.id = ANY($3))
         ORDER BY p.posted_at, p.id",
    )
    .bind(first.posted_at - WINDOW)
    .bind(last.posted_at + WINDOW)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let docs: Vec<Doc> = context
        .into_iter()
        .map(|r| Doc {
            id: r.id,
            channel_id: r.channel_id,
            posted_at: r.posted_at,
            text: r.text,
            story_id: r.story_id,
            settled: r.settled,
        })
        .collect();
    let links = stories::link(&docs);

    let mut report = Report {
        posts: new.len(),
        repeats: links.len(),
        ..Report::default()
    };
    for post in &new {
        let signs = ads::signs(&post.text, &post.links);
        report.ads += usize::from(!signs.is_empty());
        sqlx::query(
            "UPDATE posts SET ad_signs = $2, story_id = COALESCE(story_id, $3), enriched_at = now()
             WHERE id = $1",
        )
        .bind(post.id)
        .bind(signs)
        .bind(links.get(&post.id))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEWS: &str = "Центробанк снизил ключевую ставку до 14,5% годовых, следующее заседание пройдёт 13 февраля";

    async fn add(pool: &PgPool, channel: i64, message: i32, text: &str) -> i64 {
        sqlx::query("INSERT INTO channels (id, title) VALUES ($1, 'Канал') ON CONFLICT DO NOTHING")
            .bind(channel)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query_scalar(
            "INSERT INTO posts (channel_id, message_id, posted_at, text)
             VALUES ($1, $2, to_timestamp(1800000000 + $2), $3) RETURNING id",
        )
        .bind(channel)
        .bind(message)
        .bind(text)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn story(pool: &PgPool, id: i64) -> i64 {
        sqlx::query_scalar("SELECT story FROM posts WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn marks_ads_and_joins_stories_across_batches(pool: PgPool) {
        let first = add(&pool, 1, 1, NEWS).await;
        let ad = add(&pool, 1, 2, "Кроссовки дёшево. erid: 2VtzqwXyZab").await;
        let report = enrich_batch(&pool).await.unwrap();
        assert_eq!(
            report,
            Report {
                posts: 2,
                ads: 1,
                repeats: 0
            }
        );
        assert_eq!(enrich_batch(&pool).await.unwrap(), Report::default());

        let repeat = add(&pool, 2, 3, NEWS).await;
        assert_eq!(enrich_batch(&pool).await.unwrap().repeats, 1);
        assert_eq!(story(&pool, repeat).await, first);
        assert_eq!(story(&pool, ad).await, ad);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn recounting_a_post_keeps_its_story(pool: PgPool) {
        let first = add(&pool, 1, 1, NEWS).await;
        let repeat = add(&pool, 2, 2, NEWS).await;
        enrich_batch(&pool).await.unwrap();
        // Так делает сборщик, когда к альбому приходит продолжение.
        sqlx::query("UPDATE posts SET enriched_at = NULL")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(enrich_batch(&pool).await.unwrap().posts, 2);
        assert_eq!(story(&pool, first).await, first);
        assert_eq!(story(&pool, repeat).await, first);
    }
}
