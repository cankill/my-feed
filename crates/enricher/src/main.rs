//! Ищет рекламу, дайджесты и повторы, переводит иностранные посты.
//! Работает отдельно: если остановится, лента продолжит открываться.

mod ads;
mod digest;
mod enrich;
mod markup;
mod omlx;
mod same;
mod stories;
mod translate;

use std::time::Duration;

use feed_core::{optional_env, required_env};
use sqlx::PgPool;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::enrich::enrich_batch;
use crate::omlx::Omlx;
use crate::same::compare_batch;
use crate::translate::translate_batch;

const IDLE: Duration = Duration::from_secs(15);
/// Сколько ждать, если oMLX выключена.
const NO_MODEL: Duration = Duration::from_secs(60);

/// `None`, если модель не настроена.
fn model() -> anyhow::Result<Option<Omlx>> {
    let (Some(key), Some(model)) = (optional_env("OMLX_KEY"), optional_env("OMLX_MODEL")) else {
        return Ok(None);
    };
    let base = optional_env("OMLX_URL").unwrap_or_else(|| "http://127.0.0.1:8000".into());
    Omlx::new(base, key, model).map(Some)
}

/// Всё, для чего нужна модель: перевод, а потом поиск повторов, в том числе по переводу.
async fn ask_model(pool: &PgPool, model: &Omlx) -> anyhow::Result<()> {
    let translated = translate_batch(pool, model).await?;
    if translated > 0 {
        tracing::info!("переведено: {translated}");
    }
    let repeats = compare_batch(pool, model).await?;
    if repeats > 0 {
        tracing::info!("та же новость другими словами: {repeats}");
    }
    Ok(())
}

async fn work_with_model(pool: &PgPool, model: Option<Omlx>) {
    let Some(model) = model else {
        tracing::info!("перевод и поиск пересказов выключены: не заданы OMLX_KEY и OMLX_MODEL");
        return std::future::pending().await;
    };
    let mut available = true;
    loop {
        let result = ask_model(pool, &model).await;
        if let Err(e) = model.release().await {
            tracing::warn!("модель осталась в памяти: {e:#}");
        }
        // oMLX может быть выключена подолгу, одной записи в журнале достаточно.
        if let Err(e) = &result
            && available
        {
            tracing::warn!("перевод и поиск пересказов подождут: {e:#}");
        }
        available = result.is_ok();
        tokio::time::sleep(if available { IDLE } else { NO_MODEL }).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,enricher=info".into()),
        )
        .init();
    let model = model()?;
    let pool = feed_core::connect(&required_env("DATABASE_URL")?).await?;

    let work = async {
        loop {
            match enrich_batch(&pool).await {
                Ok(r) if r.posts > 0 => {
                    tracing::info!(
                        "обработано: {}, реклама: {}, дайджесты: {}, повторы: {}",
                        r.posts,
                        r.ads,
                        r.digests,
                        r.repeats
                    );
                    continue;
                }
                Ok(_) => {}
                Err(e) => tracing::error!("обработка не удалась: {e}"),
            }
            tokio::time::sleep(IDLE).await;
        }
    };
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        () = work => {}
        () = work_with_model(&pool, model) => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}
