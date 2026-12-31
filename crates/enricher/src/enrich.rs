//! Обработка новых постов: связь с уже известными новостями, а также реклама и дайджесты,
//! которые сразу уходят в мусорку.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::ads;
use crate::digest::is_digest;
use crate::same::STORIES_LOCK;
use crate::stories::{self, Doc, WINDOW};
use crate::translate::is_foreign;

const BATCH: i64 = 500;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub posts: usize,
    pub ads: usize,
    pub digests: usize,
    pub repeats: usize,
}

#[derive(sqlx::FromRow)]
struct New {
    id: i64,
    channel_id: i64,
    username: Option<String>,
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
    sqlx::query(STORIES_LOCK).execute(&mut *tx).await?;
    // FOR UPDATE: пока считаем, сборщик не допишет подпись к альбому незаметно для нас.
    let new: Vec<New> = sqlx::query_as(
        "SELECT p.id, p.channel_id, c.username, p.posted_at, p.text, p.links
         FROM posts p JOIN channels c ON c.id = p.channel_id
         WHERE p.enriched_at IS NULL AND NOT p.summary ORDER BY p.posted_at, p.id LIMIT $1 FOR UPDATE OF p",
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
         WHERE p.posted_at BETWEEN $1 AND $2 AND NOT p.summary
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
    let mut digests = Vec::new();
    for post in &new {
        let digest = is_digest(
            &post.text,
            &post.links,
            post.channel_id,
            post.username.as_deref(),
        );
        if digest {
            digests.push(post.id);
        }
        let signs = ads::signs(&post.text, &post.links);
        report.ads += usize::from(!signs.is_empty());
        sqlx::query(
            "UPDATE posts SET ad_signs = $2, -- Дайджест похож на посты, которые пересказывает. Вместе с ним они бы тоже
                 -- ушли в мусорку, поэтому с другими новостями его не связываем.
                 story_id = CASE WHEN NOT $5 THEN COALESCE(story_id, $3) END,
                 foreign_text = $4, enriched_at = now(), compared_at = NULL
             WHERE id = $1",
        )
        .bind(post.id)
        .bind(signs)
        .bind(links.get(&post.id))
        .bind(is_foreign(&post.text))
        .bind(digest)
        .execute(&mut *tx)
        .await?;
    }
    report.digests = digests.len();
    // Решение человека важнее: разобранные и возвращённые им новости не трогаем.
    sqlx::query(
        "INSERT INTO swipes (post_id, verdict, reason, auto)
         SELECT DISTINCT ON (p.story) p.id, 'trash',
                CASE WHEN p.ad_signs <> '{}' THEN 'ad' ELSE 'digest' END, true
         FROM posts p
         WHERE p.id = ANY($1) AND (p.ad_signs <> '{}' OR p.id = ANY($2))
           AND NOT EXISTS (SELECT 1 FROM posts m LEFT JOIN swipes s ON s.post_id = m.id
                           WHERE m.story = p.story AND (m.returned OR s.post_id IS NOT NULL))
         ORDER BY p.story, p.posted_at, p.id",
    )
    .bind(&ids)
    .bind(&digests)
    .execute(&mut *tx)
    .await?;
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
                digests: 0,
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
    async fn digests_go_to_trash_without_the_news_they_retell(pool: PgPool) {
        let news = add(&pool, 7, 1, NEWS).await;
        enrich_batch(&pool).await.unwrap();
        let digest = add(&pool, 7, 2, &format!("{NEWS} t.me/c/7/1 t.me/c/7/3")).await;
        let other = add(&pool, 8, 3, &format!("{NEWS} t.me/c/7/1 t.me/c/7/3")).await;
        let report = enrich_batch(&pool).await.unwrap();
        assert_eq!((report.ads, report.digests), (0, 1));
        assert_eq!(in_trash(&pool).await, [(digest, true)]);
        assert_eq!(story(&pool, digest).await, digest);
        assert_eq!(
            story(&pool, other).await,
            news,
            "чужие ссылки — не дайджест"
        );

        // Человек вернул: после правки автора второй раз не выбрасываем.
        feed_core::posts::undo(&pool, digest).await.unwrap();
        sqlx::query("UPDATE posts SET enriched_at = NULL")
            .execute(&pool)
            .await
            .unwrap();
        enrich_batch(&pool).await.unwrap();
        assert_eq!(in_trash(&pool).await, []);
    }

    async fn in_trash(pool: &PgPool) -> Vec<(i64, bool)> {
        sqlx::query_as("SELECT post_id, auto FROM swipes WHERE verdict = 'trash' ORDER BY post_id")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn marked_ads_go_to_trash_until_returned(pool: PgPool) {
        const AD: &str =
            "Новая коллекция кроссовок уже в магазинах города, приходите. erid: 2VtzqwXyZab";
        let ad = add(&pool, 1, 1, AD).await;
        let maybe = add(&pool, 1, 2, "Только сегодня скидка до 40% на курс").await;
        add(&pool, 1, 4, "Завтра в городе ожидается сильный снег").await;
        let liked = add(&pool, 1, 3, "Лучшая реклама\n\n#реклама").await;
        feed_core::posts::swipe(&pool, liked, feed_core::posts::Verdict::Like, None)
            .await
            .unwrap();
        let before = feed_core::posts::feed(&pool, None, 10).await.unwrap();
        assert_eq!(before.remaining, 0, "непроверенные посты ещё не показываем");

        enrich_batch(&pool).await.unwrap();
        assert_eq!(in_trash(&pool).await, [(ad, true), (maybe, true)]);
        let feed = feed_core::posts::feed(&pool, None, 10).await.unwrap();
        assert_eq!((feed.posts.len(), feed.remaining), (1, 1));

        // Вернули в ленту: ни пересчёт, ни повтор в другом канале её не выбросят.
        feed_core::posts::undo(&pool, ad).await.unwrap();
        sqlx::query("UPDATE posts SET enriched_at = NULL")
            .execute(&pool)
            .await
            .unwrap();
        let repeat = add(&pool, 2, 5, AD).await;
        enrich_batch(&pool).await.unwrap();
        assert_eq!(story(&pool, repeat).await, ad);
        assert_eq!(in_trash(&pool).await, [(maybe, true)]);

        // Выбросил человек — это уже его решение.
        feed_core::posts::swipe(&pool, ad, feed_core::posts::Verdict::Trash, None)
            .await
            .unwrap();
        assert_eq!(in_trash(&pool).await, [(ad, false), (maybe, true)]);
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
