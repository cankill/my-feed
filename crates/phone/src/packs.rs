//! Картинки для телефона. Лежат в канале пачками: одна пачка — одно сообщение с файлом.
//! Когда все посты пачки разобраны, её сообщение достаётся новым картинкам.

use std::collections::HashSet;

use serde::Serialize;
use sqlx::{FromRow, PgPool};

use crate::bot::Bot;
use crate::crypt::Crypt;

pub const PICTURES: &str = "pictures.bin";
/// Телефон скачивает пачку целиком, поэтому она небольшая.
const PACK_BYTES: usize = 1_500_000;
/// Сколько пачек выкладывать за раз: Telegram ограничивает частоту сообщений.
const PER_PASS: usize = 3;

#[derive(Clone, Serialize, FromRow)]
pub struct Pack {
    file_id: String,
    pictures: Vec<i64>,
}

pub struct Packs<'a> {
    pub pool: &'a PgPool,
    pub bot: &'a Bot,
    pub crypt: &'a Crypt,
    pub channel: i64,
    pub place: &'a str,
}

impl Packs<'_> {
    /// Пачки, в которых есть нужные картинки. `wanted` — от самых важных к наименее важным.
    pub async fn having(&self, wanted: &[i64]) -> sqlx::Result<Vec<Pack>> {
        sqlx::query_as(
            "SELECT file_id, pictures FROM phone_packs
             WHERE place = $1 AND pictures && $2 ORDER BY message_id",
        )
        .bind(self.place)
        .bind(wanted)
        .fetch_all(self.pool)
        .await
    }

    /// Выкладывает картинки, которых ещё нет в канале. За раз — не больше нескольких пачек.
    pub async fn upload(&self, wanted: &[i64]) -> anyhow::Result<()> {
        for _ in 0..PER_PASS {
            let packed = self.having(wanted).await?;
            let packed: HashSet<i64> = packed.into_iter().flat_map(|p| p.pictures).collect();
            let rest: Vec<i64> = wanted
                .iter()
                .copied()
                .filter(|id| !packed.contains(id))
                .collect();
            let batch = self.next_batch(&rest).await?;
            if batch.is_empty() {
                break;
            }
            self.publish(&batch, wanted).await?;
        }
        Ok(())
    }

    async fn next_batch(&self, ids: &[i64]) -> sqlx::Result<Vec<(i64, Vec<u8>)>> {
        // Сумма размеров нарастающим итогом: берём картинки, пока пачка не заполнится.
        sqlx::query_as(
            "SELECT id, bytes FROM (
                 SELECT i.id, i.bytes, w.n,
                        sum(length(i.bytes)) OVER (ORDER BY w.n) - length(i.bytes) AS before
                 FROM unnest($1::bigint[]) WITH ORDINALITY AS w (id, n)
                 JOIN pictures i ON i.id = w.id
             ) t WHERE before < $2 ORDER BY n",
        )
        .bind(ids)
        .bind(PACK_BYTES as i64)
        .fetch_all(self.pool)
        .await
    }

    async fn publish(&self, batch: &[(i64, Vec<u8>)], wanted: &[i64]) -> anyhow::Result<()> {
        let sealed = self.crypt.seal(PICTURES, &join(batch)?)?;
        let ids: Vec<i64> = batch.iter().map(|(id, _)| *id).collect();
        let free: Option<i64> = sqlx::query_scalar(
            "SELECT message_id FROM phone_packs
             WHERE place = $1 AND NOT pictures && $2 ORDER BY message_id LIMIT 1",
        )
        .bind(self.place)
        .bind(wanted)
        .fetch_optional(self.pool)
        .await?;

        let mut sent = None;
        if let Some(old) = free {
            sent = self
                .bot
                .replace(self.channel, old, PICTURES, sealed.clone())
                .await?;
            if sent.is_none() {
                sqlx::query("DELETE FROM phone_packs WHERE place = $1 AND message_id = $2")
                    .bind(self.place)
                    .bind(old)
                    .execute(self.pool)
                    .await?;
            }
        }
        let sent = match sent {
            Some(sent) => sent,
            None => self.bot.send(self.channel, PICTURES, sealed).await?,
        };
        sqlx::query(
            "INSERT INTO phone_packs (place, message_id, file_id, pictures) VALUES ($1, $2, $3, $4)
             ON CONFLICT (place, message_id) DO UPDATE
                 SET file_id = excluded.file_id, pictures = excluded.pictures",
        )
        .bind(self.place)
        .bind(sent.message_id)
        .bind(sent.file_id)
        .bind(ids)
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

/// Длина заголовка (4 байта, младший первым), заголовок `[[id, размер], …]`, картинки подряд.
fn join(batch: &[(i64, Vec<u8>)]) -> anyhow::Result<Vec<u8>> {
    let sizes: Vec<(i64, usize)> = batch.iter().map(|(id, b)| (*id, b.len())).collect();
    let header = serde_json::to_vec(&sizes)?;
    let mut file = u32::try_from(header.len())?.to_le_bytes().to_vec();
    file.extend(header);
    for (_, bytes) in batch {
        file.extend(bytes);
    }
    Ok(file)
}
