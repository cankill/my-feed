//! HTTP-обёртка над `feed_core::posts`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use feed_core::posts::{self, Feed, Post, Reason, Verdict};
use serde::Deserialize;
use sqlx::PgPool;

const PAGE: i64 = 20;

pub struct ApiError(sqlx::Error);

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        tracing::error!("ошибка базы: {}", self.0);
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

#[derive(Deserialize)]
pub struct After {
    /// Последний пост, который уже есть на экране.
    after: Option<i64>,
}

pub async fn feed(
    State(pool): State<PgPool>,
    Query(page): Query<After>,
) -> Result<Json<Feed>, ApiError> {
    Ok(Json(posts::feed(&pool, page.after, PAGE).await?))
}

pub async fn swiped(
    State(pool): State<PgPool>,
    Path(verdict): Path<Verdict>,
    Query(page): Query<After>,
) -> Result<Json<Vec<Post>>, ApiError> {
    Ok(Json(posts::swiped(&pool, verdict, page.after, PAGE).await?))
}

#[derive(Deserialize)]
pub struct Swipe {
    verdict: Verdict,
    reason: Option<Reason>,
}

pub async fn swipe(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
    Json(swipe): Json<Swipe>,
) -> Result<StatusCode, ApiError> {
    if !matches!(swipe.verdict, Verdict::Trash) && swipe.reason.is_some() {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let found = posts::swipe(&pool, id, swipe.verdict, swipe.reason).await?;
    Ok(match found {
        true => StatusCode::NO_CONTENT,
        false => StatusCode::NOT_FOUND,
    })
}

pub async fn undo(State(pool): State<PgPool>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    posts::undo(&pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn summary_on(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    set_summary_only(&pool, id, true).await
}

pub async fn summary_off(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    set_summary_only(&pool, id, false).await
}

async fn set_summary_only(pool: &PgPool, id: i64, on: bool) -> Result<StatusCode, ApiError> {
    Ok(match posts::set_summary_only(pool, id, on).await? {
        true => StatusCode::NO_CONTENT,
        false => StatusCode::NOT_FOUND,
    })
}

pub async fn picture(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    Ok(match posts::picture(&pool, id).await? {
        Some(bytes) => ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}
