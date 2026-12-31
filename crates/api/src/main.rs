mod auth;
mod posts;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use axum::routing::{get, put};
use axum::{Router, middleware};
use feed_core::{optional_env, required_env};
use sqlx::PgPool;
use tokio::signal::unix::{SignalKind, signal};
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

use crate::auth::{Auth, require_owner};

fn app(pool: PgPool, auth: Auth, web_dir: &Path) -> Router {
    let api = Router::new()
        .route("/feed", get(posts::feed))
        .route("/swiped/{verdict}", get(posts::swiped))
        .route("/pictures/{id}", get(posts::picture))
        .route("/posts/{id}/swipe", put(posts::swipe).delete(posts::undo))
        .route(
            "/posts/{id}/summary",
            put(posts::summary_on).delete(posts::summary_off),
        )
        .layer(middleware::from_fn_with_state(
            Arc::new(auth),
            require_owner,
        ))
        .with_state(pool);
    Router::new()
        .nest("/api", api)
        .fallback_service(ServeDir::new(web_dir))
        .layer(TraceLayer::new_for_http())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,api=info".into()),
        )
        .init();

    let owner_id = optional_env("OWNER_ID")
        .map(|v| v.trim().parse())
        .transpose()
        .context("OWNER_ID должен быть числом")?;
    let auth = Auth::new(
        optional_env("BOT_TOKEN"),
        owner_id,
        optional_env("LOCAL_KEY"),
    )?;
    let web_dir = optional_env("WEB_DIR").unwrap_or_else(|| "web/dist".into());
    let bind: SocketAddr = optional_env("BIND")
        .unwrap_or_else(|| "127.0.0.1:8080".into())
        .parse()
        .context("BIND должен быть вида 127.0.0.1:8080")?;

    let pool = feed_core::connect(&required_env("DATABASE_URL")?).await?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!("лента открыта на http://{bind}");

    let mut terminate = signal(SignalKind::terminate())?;
    axum::serve(listener, app(pool, auth, Path::new(&web_dir)))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    async fn call(pool: &PgPool, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let auth = Auth::new(None, None, Some(KEY.into())).unwrap();
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("key {KEY}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app(pool.clone(), auth, Path::new("нет"))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn ids(posts: &Value) -> Vec<i64> {
        let posts = posts.as_array().unwrap();
        posts.iter().map(|p| p["id"].as_i64().unwrap()).collect()
    }

    /// Посты 1..=n, чем больше номер, тем свежее. По два поста на одну секунду.
    async fn seed(pool: &PgPool, n: i32) {
        sqlx::raw_sql("INSERT INTO channels (id, title, username) VALUES (5, 'Раст', 'rust')")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO posts (channel_id, message_id, posted_at, text, enriched_at)
             SELECT 5, i, to_timestamp(1800000000 + i / 2), 'Пост ' || i, now()
             FROM generate_series(1, $1) i ORDER BY i",
        )
        .bind(n)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn pages_cover_the_feed_without_gaps(pool: PgPool) {
        seed(&pool, 45).await;
        let mut seen = Vec::new();
        let mut path = "/api/feed".to_owned();
        loop {
            let (status, page) = call(&pool, "GET", &path, Value::Null).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(page["remaining"], 45);
            let page = ids(&page["posts"]);
            let Some(last) = page.last() else { break };
            path = format!("/api/feed?after={last}");
            seen.extend(page);
        }
        assert_eq!(seen, (1..=45).rev().collect::<Vec<_>>());
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn swipe_reason_and_undo(pool: PgPool) {
        seed(&pool, 3).await;
        let swipe = "/api/posts/3/swipe";
        let trash = json!({"verdict": "trash"});
        assert_eq!(
            call(&pool, "PUT", swipe, trash).await.0,
            StatusCode::NO_CONTENT
        );
        let with_reason = json!({"verdict": "trash", "reason": "exclude"});
        assert_eq!(
            call(&pool, "PUT", swipe, with_reason).await.0,
            StatusCode::NO_CONTENT
        );
        call(
            &pool,
            "PUT",
            "/api/posts/2/swipe",
            json!({"verdict": "like"}),
        )
        .await;

        let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
        assert_eq!(
            (ids(&feed["posts"]), &feed["remaining"]),
            (vec![1], &json!(1))
        );
        let (_, trash) = call(&pool, "GET", "/api/swiped/trash", Value::Null).await;
        assert_eq!(trash[0]["reason"], "exclude");
        assert_eq!(trash[0]["url"], "https://t.me/rust/3");
        let (_, liked) = call(&pool, "GET", "/api/swiped/like", Value::Null).await;
        assert_eq!(ids(&liked), [2]);

        assert_eq!(
            call(&pool, "DELETE", swipe, Value::Null).await.0,
            StatusCode::NO_CONTENT
        );
        let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
        assert_eq!(ids(&feed["posts"]), [3, 1]);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn a_story_is_one_card(pool: PgPool) {
        seed(&pool, 4).await;
        // Посты 2 и 4 — одна новость.
        sqlx::raw_sql(
            "UPDATE posts SET story_id = 2 WHERE id = 4;
             UPDATE posts SET ad_signs = '{erid}' WHERE id = 2",
        )
        .execute(&pool)
        .await
        .unwrap();
        let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
        assert_eq!(
            (ids(&feed["posts"]), &feed["remaining"]),
            (vec![3, 2, 1], &json!(3))
        );
        let card = &feed["posts"][1];
        assert_eq!(
            card["copies"],
            json!([{"channel": "Раст", "url": "https://t.me/rust/4"}])
        );
        assert_eq!(card["ad_signs"], json!(["erid"]));

        // Разобрали одну карточку — повтор, пришедший позже, уже не покажем.
        call(
            &pool,
            "PUT",
            "/api/posts/2/swipe",
            json!({"verdict": "like"}),
        )
        .await;
        sqlx::raw_sql("UPDATE posts SET story_id = 2 WHERE id = 3")
            .execute(&pool)
            .await
            .unwrap();
        let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
        assert_eq!(
            (ids(&feed["posts"]), &feed["remaining"]),
            (vec![1], &json!(1))
        );

        // До склейки свайпнули оба поста: возврат одного возвращает всю новость.
        sqlx::raw_sql("INSERT INTO swipes (post_id, verdict) VALUES (4, 'trash')")
            .execute(&pool)
            .await
            .unwrap();
        call(&pool, "DELETE", "/api/posts/2/swipe", Value::Null).await;
        let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
        assert_eq!(ids(&feed["posts"]), [2, 1]);
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn channel_leaves_the_feed_for_summaries_and_comes_back(pool: PgPool) {
        seed(&pool, 4).await;
        // Новость 1 есть и в другом канале, его пост 5 вышел позже.
        sqlx::raw_sql(
            "INSERT INTO channels (id, title) VALUES (6, 'Другой');
             INSERT INTO posts (channel_id, message_id, posted_at, text, enriched_at, story_id)
             VALUES (6, 1, to_timestamp(1800000100), 'Повтор', now(), 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let feed = async || {
            let (_, feed) = call(&pool, "GET", "/api/feed", Value::Null).await;
            let posts = ids(&feed["posts"]);
            assert_eq!(feed["remaining"], posts.len());
            posts
        };
        let send = async |method, path| call(&pool, method, path, Value::Null).await.0;
        assert_eq!(feed().await, [4, 3, 2, 1]);
        // Раньше этот пост возвращали в ленту: теперь он уходит вместе с каналом.
        send("DELETE", "/api/posts/3/swipe").await;

        assert_eq!(
            send("PUT", "/api/posts/3/summary").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(feed().await, [5], "новость другого канала осталась");
        // А этот вернули уже при включённом саммари.
        send("DELETE", "/api/posts/2/swipe").await;
        assert_eq!(feed().await, [5, 2]);

        // Посты 1 и 2 пересказаны: после выключения в ленту вернутся только остальные.
        sqlx::raw_sql(
            "UPDATE posts SET shown = false;
             UPDATE channels SET summarized_id = 2 WHERE id = 5",
        )
        .execute(&pool)
        .await
        .unwrap();
        send("DELETE", "/api/posts/3/summary").await;
        assert_eq!(feed().await, [5, 4, 3]);
        assert_eq!(
            send("PUT", "/api/posts/99/summary").await,
            StatusCode::NOT_FOUND
        );
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn bad_swipes_are_refused(pool: PgPool) {
        seed(&pool, 1).await;
        let like = json!({"verdict": "like"});
        assert_eq!(
            call(&pool, "PUT", "/api/posts/99/swipe", like).await.0,
            StatusCode::NOT_FOUND
        );
        for body in [
            json!({"verdict": "like", "reason": "ad"}),
            json!({"verdict": "maybe"}),
        ] {
            let (status, _) = call(&pool, "PUT", "/api/posts/1/swipe", body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }
    }

    #[sqlx::test(migrator = "feed_core::MIGRATOR")]
    async fn api_is_closed_without_a_key(pool: PgPool) {
        for path in ["/api/feed", "/api/swiped/like"] {
            let auth = Auth::new(None, None, Some(KEY.into())).unwrap();
            let request = Request::get(path).body(Body::empty()).unwrap();
            let response = app(pool.clone(), auth, Path::new("нет"))
                .oneshot(request)
                .await;
            assert_eq!(response.unwrap().status(), StatusCode::UNAUTHORIZED);
        }
    }
}
