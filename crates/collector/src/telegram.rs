//! Чтение каналов через `grammers`. Здесь нет ни одного вызова, который что-то
//! публикует или меняет в аккаунте, даже отметок о прочтении.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, anyhow};
use chrono::DateTime;
use grammers_client::media::Media;
use grammers_client::message::Message;
use grammers_client::peer::Peer;
use grammers_client::{Client, SignInError, tl};
use grammers_mtsender::{InvocationError, SenderPool};
use grammers_session::types::PeerRef;

use crate::session::EncryptedSession;
use crate::source::{Batch, Channel, MediaKind, Post, Source, SourceError};

pub struct Telegram {
    client: Client,
    /// Ссылки с правом доступа к каналам, полученные при последнем обходе подписок.
    refs: Mutex<HashMap<i64, PeerRef>>,
}

impl Telegram {
    pub fn connect(session: EncryptedSession, api_id: i32) -> Self {
        let SenderPool { runner, handle, .. } = SenderPool::new(Arc::new(session), api_id);
        let client = Client::new(handle);
        tokio::spawn(runner.run());
        Self {
            client,
            refs: Mutex::default(),
        }
    }

    pub async fn is_authorized(&self) -> anyhow::Result<bool> {
        self.client
            .is_authorized()
            .await
            .context("не удалось связаться с Telegram")
    }

    /// Вход с вводом в терминале. Возвращает числовой ID владельца аккаунта.
    pub async fn login(&self, api_hash: &str) -> anyhow::Result<i64> {
        if !self.is_authorized().await? {
            let phone = prompt("Телефон в международном формате: ")?;
            let token = self.client.request_login_code(&phone, api_hash).await?;
            let code = prompt("Код из Telegram: ")?;
            match self.client.sign_in(&token, &code).await {
                Ok(_) => {}
                Err(SignInError::PasswordRequired(token)) => {
                    let hint = token.hint().unwrap_or("нет").to_owned();
                    let password = rpassword::prompt_password(format!(
                        "Облачный пароль (подсказка: {hint}): "
                    ))?;
                    self.client.check_password(token, password.trim()).await?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let me = self.client.get_me().await?;
        me.id()
            .bare_id()
            .ok_or_else(|| anyhow!("Telegram не вернул ID пользователя"))
    }
}

fn prompt(message: &str) -> std::io::Result<String> {
    use std::io::Write;
    print!("{message}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

impl Source for Telegram {
    async fn channels(&self) -> Result<Vec<Channel>, SourceError> {
        let mut found = Vec::new();
        let mut refs = HashMap::new();
        let mut dialogs = self.client.iter_dialogs();
        while let Some(dialog) = dialogs.next().await.map_err(convert)? {
            let Peer::Channel(channel) = dialog.peer() else {
                continue;
            };
            let id = channel.raw.id;
            refs.insert(id, dialog.peer_ref());
            found.push(Channel {
                id,
                title: channel.title().to_owned(),
                username: channel
                    .username()
                    .or_else(|| channel.usernames().first().copied())
                    .map(str::to_owned),
                latest_message_id: dialog.last_message.as_ref().map_or(0, Message::id),
            });
        }
        *self.refs.lock().unwrap() = refs;
        Ok(found)
    }

    async fn posts(
        &self,
        channel_id: i64,
        after: Option<i32>,
        limit: usize,
    ) -> Result<Batch, SourceError> {
        let peer = self.refs.lock().unwrap().get(&channel_id).copied();
        let peer = peer.ok_or_else(|| anyhow!("канал {channel_id} не найден среди подписок"))?;

        let mut messages = self.client.iter_messages(peer).limit(limit);
        if let Some(after) = after {
            messages = messages.offset_id(after).reverse(true);
        }

        let mut batch = Batch::default();
        while let Some(message) = messages.next().await.map_err(convert)? {
            batch.last_seen_id = batch.last_seen_id.max(Some(message.id()));
            batch.posts.extend(to_post(&message));
        }
        batch.posts.sort_by_key(|p| p.message_id);
        Ok(batch)
    }
}

/// `None` для служебных сообщений («канал переименован») и пустых постов.
fn to_post(message: &Message) -> Option<Post> {
    if message.action().is_some() {
        return None;
    }
    let text = message.text().trim().to_owned();
    let media = message.media().and_then(|m| media_kind(&m));
    if text.is_empty() && media.is_none() {
        return None;
    }
    Some(Post {
        message_id: message.id(),
        grouped_id: message.grouped_id(),
        posted_at: DateTime::from_timestamp(message.date().as_second(), 0)?,
        text,
        links: hidden_links(message),
        media,
    })
}

fn hidden_links(message: &Message) -> Vec<String> {
    let in_text = message
        .fmt_entities()
        .into_iter()
        .flatten()
        .filter_map(|entity| match entity {
            tl::enums::MessageEntity::TextUrl(link) => Some(link.url.clone()),
            _ => None,
        });
    let rows = match message.reply_markup() {
        Some(tl::enums::ReplyMarkup::ReplyInlineMarkup(markup)) => markup.rows,
        _ => Vec::new(),
    };
    let in_buttons = rows
        .into_iter()
        .flat_map(|tl::enums::KeyboardInlineButtonRow::Row(row)| row.buttons)
        .filter_map(
            |tl::enums::KeyboardInlineButton::Button(button)| match button.r#type {
                tl::enums::InlineButtonType::Url(link) => Some(link.url),
                _ => None,
            },
        );
    in_text.chain(in_buttons).collect()
}

fn media_kind(media: &Media) -> Option<MediaKind> {
    Some(match media {
        Media::Photo(_) => MediaKind::Photo,
        Media::Document(doc) => match doc.mime_type().unwrap_or_default() {
            mime if mime.starts_with("video/") => MediaKind::Video,
            mime if mime.starts_with("audio/") => MediaKind::Audio,
            _ => MediaKind::File,
        },
        Media::Poll(_) => MediaKind::Poll,
        // Превью ссылки: сама ссылка уже есть в тексте.
        Media::WebPage(_) => return None,
        _ => MediaKind::Other,
    })
}

fn convert(error: InvocationError) -> SourceError {
    match &error {
        InvocationError::Rpc(rpc) if rpc.code == 420 => {
            SourceError::Wait(Duration::from_secs(rpc.value.unwrap_or(60).into()))
        }
        InvocationError::Rpc(rpc) if rpc.code == 401 => SourceError::LoggedOut,
        _ => SourceError::Other(error.into()),
    }
}
