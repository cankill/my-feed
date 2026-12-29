//! Ищет рекламу и повторы. Работает отдельно: если остановится, лента продолжит открываться.

mod ads;
mod enrich;
mod stories;

use std::time::Duration;

use feed_core::required_env;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::enrich::enrich_batch;

const IDLE: Duration = Duration::from_secs(15);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,enricher=info".into()),
        )
        .init();
    let pool = feed_core::connect(&required_env("DATABASE_URL")?).await?;

    let work = async {
        loop {
            match enrich_batch(&pool).await {
                Ok(r) if r.posts > 0 => {
                    tracing::info!(
                        "обработано: {}, реклама: {}, повторы: {}",
                        r.posts,
                        r.ads,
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
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}
