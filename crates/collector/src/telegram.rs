//! Чтение каналов через `grammers`. Единственный вызов, который что-то меняет
//! в аккаунте, — отметка о прочтении (`mark_read`), и то если она включена.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, anyhow};
use chrono::DateTime;
use grammers_client::media::{Document, Media, Photo, PhotoSize};
use grammers_client::message::Message;
use grammers_client::peer::Peer;
use grammers_client::{Client, SignInError, tl};
use grammers_mtsender::{InvocationError, SenderPool};
use grammers_session::types::PeerRef;

use crate::rich::{Article, article};
use crate::session::EncryptedSession;
use crate::source::{
    Batch, Button, Channel, ChatBatch, ChatMessage, Details, Entity, Layout, MediaKind, Picture,
    Post, Preview, Source, SourceError,
};

pub struct Telegram {
    client: Client,
    /// Имена общих чатов, из которых нужны выжимки, без `@`.
    chats: Vec<String>,
    /// Ссылки с правом доступа к каналам, полученные при последнем обходе подписок.
    refs: Mutex<HashMap<i64, PeerRef>>,
}

impl Telegram {
    pub fn connect(session: EncryptedSession, api_id: i32, chats: Vec<String>) -> Self {
        let SenderPool { runner, handle, .. } = SenderPool::new(Arc::new(session), api_id);
        let client = Client::new(handle);
        tokio::spawn(runner.run());
        Self {
            client,
            chats,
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
            let (id, title, usernames, chat) = match dialog.peer() {
                Peer::Channel(c) => {
                    let names = c.username().into_iter().chain(c.usernames());
                    (Some(c.raw.id), c.title(), names.collect::<Vec<_>>(), false)
                }
                Peer::Group(g) => {
                    let names = g.username().into_iter().chain(g.usernames());
                    let title = g.title().unwrap_or_default();
                    (g.id().bare_id(), title, names.collect(), true)
                }
                _ => continue,
            };
            let Some(id) = id else { continue };
            // Чаты читаем только те, которые назвал владелец.
            let wanted = |name: &&str| self.chats.iter().any(|c| c.eq_ignore_ascii_case(name));
            if chat && !usernames.iter().any(wanted) {
                continue;
            }
            let (unread, read_until) = match &dialog.raw {
                tl::enums::Dialog::Dialog(d) => (d.unread_count, d.read_inbox_max_id),
                _ => (0, 0),
            };
            refs.insert(id, dialog.peer_ref());
            found.push(Channel {
                id,
                title: title.to_owned(),
                username: usernames.first().map(|&name| name.to_owned()),
                latest_message_id: dialog.last_message.as_ref().map_or(0, Message::id),
                unread: unread.try_into().unwrap_or(0),
                read_until,
                chat,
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
        let peer = self.peer(channel_id)?;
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

    async fn messages(
        &self,
        chat_id: i64,
        after: Option<i32>,
        limit: usize,
    ) -> Result<ChatBatch, SourceError> {
        let peer = self.peer(chat_id)?;
        let mut messages = self.client.iter_messages(peer).limit(limit);
        if let Some(after) = after {
            messages = messages.offset_id(after).reverse(true);
        }
        let mut batch = ChatBatch::default();
        while let Some(message) = messages.next().await.map_err(convert)? {
            batch.last_seen_id = batch.last_seen_id.max(Some(message.id()));
            batch.messages.extend(to_chat_message(&message));
        }
        Ok(batch)
    }

    async fn details(
        &self,
        channel_id: i64,
        message_id: i32,
        grouped_id: Option<i64>,
    ) -> Result<Option<Details>, SourceError> {
        // Части альбома идут подряд, их не больше десяти, а какая из них у нас — неизвестно.
        let ids: Vec<i32> = match grouped_id {
            Some(_) => ((message_id - 9).max(1)..=message_id + 9).collect(),
            None => vec![message_id],
        };
        let peer = self.peer(channel_id)?;
        let messages = self.client.get_messages_by_id(peer, &ids).await;
        let parts: Vec<Message> = messages
            .map_err(convert)?
            .into_iter()
            .flatten()
            .filter(|m| matches!(m.raw, tl::enums::Message::Message(_)))
            .filter(|m| m.grouped_id() == grouped_id)
            .collect();
        // Подпись альбома может стоять под любой его частью.
        let with_text = parts.iter().find(|m| !m.text().trim().is_empty());
        let Some(main) = with_text.or(parts.first()) else {
            return Ok(None);
        };

        let mut media: Vec<Media> = parts.iter().filter_map(Message::media).collect();
        let mut links: Vec<String> = parts.iter().flat_map(hidden_links).collect();
        let (text, entities) = match rich(main) {
            Some(short) => {
                let full = match short.part {
                    true => self.full_article(peer, main.id()).await?,
                    false => None,
                };
                let rich = full.as_ref().unwrap_or(short);
                let article = article(rich);
                media.extend(article_media(rich, &article));
                links = urls(&article.entities).chain(button_urls(main)).collect();
                trimmed(&article.text, article.entities)
            }
            None => content(main),
        };
        let mut details = Details {
            text,
            links,
            layout: Layout {
                entities,
                preview: None,
                buttons: buttons(main),
                text_first: matches!(&main.raw,
                    tl::enums::Message::Message(m) if m.invert_media),
                files: media.iter().filter_map(file_name).collect(),
            },
            pictures: Vec::new(),
        };
        for media in &media {
            if let Some(preview) = preview(media) {
                details.layout.preview = Some(preview);
            }
            if let Some((sizes, video)) = picture_sizes(media)
                && let Some(size) = best_size(sizes)
            {
                details.pictures.extend(self.picture(size, video).await?);
            }
        }
        Ok(Some(details))
    }

    async fn mark_read(&self, channel_id: i64, until: i32) -> Result<(), SourceError> {
        let request = tl::functions::channels::ReadHistory {
            channel: self.peer(channel_id)?.into(),
            max_id: until,
        };
        self.client.invoke(&request).await.map_err(convert)?;
        Ok(())
    }
}

impl Telegram {
    fn peer(&self, channel_id: i64) -> anyhow::Result<PeerRef> {
        let peer = self.refs.lock().unwrap().get(&channel_id).copied();
        peer.ok_or_else(|| anyhow!("канал {channel_id} не найден среди подписок"))
    }

    /// Длинную статью Telegram присылает с сообщением не целиком, полную отдаёт отдельно.
    async fn full_article(
        &self,
        peer: PeerRef,
        id: i32,
    ) -> Result<Option<tl::types::RichMessage>, SourceError> {
        use tl::enums::messages::Messages as M;
        let request = tl::functions::messages::GetRichMessage {
            peer: peer.into(),
            id,
        };
        let messages = match self.client.invoke(&request).await.map_err(convert)? {
            M::Messages(m) => m.messages,
            M::Slice(m) => m.messages,
            M::ChannelMessages(m) => m.messages,
            M::NotModified(_) => Vec::new(),
        };
        Ok(messages.into_iter().find_map(|message| match message {
            tl::enums::Message::Message(m) if m.id == id => m
                .rich_message
                .map(|tl::enums::RichMessage::Message(rich)| rich),
            _ => None,
        }))
    }

    /// `None`, если Telegram отказался отдать именно эту картинку: пост покажем без неё.
    async fn picture(
        &self,
        (size, width, height): (PhotoSize, i32, i32),
        video: bool,
    ) -> Result<Option<Picture>, SourceError> {
        let mut bytes = Vec::new();
        let mut download = self.client.iter_download(&size);
        loop {
            match download.next().await.map_err(convert_download) {
                Ok(Some(chunk)) => bytes.extend(chunk),
                Ok(None) => break,
                Err(Some(error)) => return Err(error),
                Err(None) => return Ok(None),
            }
        }
        Ok((!bytes.is_empty()).then_some(Picture {
            width,
            height,
            video,
            bytes,
        }))
    }
}

/// `None` — отказ, который повтором не исправить.
fn convert_download(error: InvocationError) -> Option<SourceError> {
    match error {
        InvocationError::Rpc(rpc) if ![401, 420].contains(&rpc.code) && rpc.code < 500 => {
            tracing::warn!("картинка пропущена: {}", rpc.name);
            None
        }
        other => Some(convert(other)),
    }
}

/// Сторона, при которой картинка хорошо выглядит на телефоне и ещё мало весит.
const GOOD_SIDE: i32 = 700;

fn best_size(sizes: Vec<PhotoSize>) -> Option<(PhotoSize, i32, i32)> {
    let sizes: Vec<_> = sizes
        .into_iter()
        .filter_map(|size| {
            let (width, height) = match &size {
                PhotoSize::Size(s) => (s.width, s.height),
                PhotoSize::Cached(s) => (s.width, s.height),
                PhotoSize::Progressive(s) => (s.width, s.height),
                _ => return None,
            };
            (width > 0 && height > 0).then_some((size, width, height))
        })
        .collect();
    let side = |s: &(PhotoSize, i32, i32)| s.1.max(s.2);
    let good = sizes
        .iter()
        .filter(|s| side(s) >= GOOD_SIDE)
        .min_by_key(|s| side(s));
    good.or(sizes.iter().max_by_key(|s| side(s))).cloned()
}

/// Размеры картинки, которой показываем вложение, и признак видео.
fn picture_sizes(media: &Media) -> Option<(Vec<PhotoSize>, bool)> {
    match media {
        Media::Photo(photo) => Some((photo.thumbs(), false)),
        Media::Document(doc) => {
            let mime = doc.mime_type().unwrap_or_default();
            if let Some(cover) = &doc.raw.video_cover {
                return Some((Photo::from_raw(cover.clone()).thumbs(), true));
            }
            let video = mime.starts_with("video/");
            (video || mime.starts_with("image/")).then(|| (doc.thumbs(), video))
        }
        Media::WebPage(web) => match &web.raw.webpage {
            tl::enums::WebPage::Page(page) => {
                let video = page.r#type.as_deref() == Some("video");
                let photo = Photo::from_raw(page.photo.clone()?);
                Some((photo.thumbs(), video))
            }
            _ => None,
        },
        _ => None,
    }
}

fn preview(media: &Media) -> Option<Preview> {
    let Media::WebPage(web) = media else {
        return None;
    };
    let tl::enums::WebPage::Page(page) = &web.raw.webpage else {
        return None;
    };
    Some(Preview {
        url: page.url.clone(),
        site: page.site_name.clone(),
        title: page.title.clone(),
        description: page.description.clone(),
    })
}

fn entities(message: &Message) -> Vec<Entity> {
    use tl::enums::MessageEntity as E;
    let all = message.fmt_entities().into_iter().flatten();
    all.filter_map(|entity| {
        let mut url = None;
        let (kind, offset, length) = match entity {
            E::Bold(e) => ("bold", e.offset, e.length),
            E::Italic(e) => ("italic", e.offset, e.length),
            E::Underline(e) => ("underline", e.offset, e.length),
            E::Strike(e) => ("strike", e.offset, e.length),
            E::Code(e) => ("code", e.offset, e.length),
            E::Pre(e) => ("pre", e.offset, e.length),
            E::Spoiler(e) => ("spoiler", e.offset, e.length),
            E::Blockquote(e) if e.collapsed => ("long_quote", e.offset, e.length),
            E::Blockquote(e) => ("quote", e.offset, e.length),
            E::Url(e) => ("url", e.offset, e.length),
            E::Email(e) => ("email", e.offset, e.length),
            E::Phone(e) => ("phone", e.offset, e.length),
            E::Mention(e) => ("mention", e.offset, e.length),
            E::TextUrl(e) => {
                url = Some(e.url.clone());
                ("link", e.offset, e.length)
            }
            _ => return None,
        };
        Some(Entity {
            kind,
            offset,
            length,
            url,
        })
    })
    .collect()
}

/// Убирает пробелы по краям текста и сдвигает разметку вслед за ним.
fn trimmed(text: &str, entities: Vec<Entity>) -> (String, Vec<Entity>) {
    let units = |s: &str| i32::try_from(s.encode_utf16().count()).unwrap_or(i32::MAX);
    let cut = units(&text[..text.len() - text.trim_start().len()]);
    let text = text.trim();
    let end = units(text);
    let entities = entities
        .into_iter()
        .filter_map(|e| {
            let from = (e.offset - cut).clamp(0, end);
            let to = (e.offset + e.length - cut).clamp(0, end);
            (to > from).then_some(Entity {
                offset: from,
                length: to - from,
                ..e
            })
        })
        .collect();
    (text.to_owned(), entities)
}

/// Статья внутри сообщения. Обычный текст у такого поста пустой.
fn rich(message: &Message) -> Option<&tl::types::RichMessage> {
    if !message.text().trim().is_empty() {
        return None;
    }
    message
        .rich_message()
        .map(|tl::enums::RichMessage::Message(rich)| rich)
}

fn content(message: &Message) -> (String, Vec<Entity>) {
    match rich(message).map(article) {
        Some(article) => trimmed(&article.text, article.entities),
        None => trimmed(message.text(), entities(message)),
    }
}

/// Картинки и файлы статьи в том порядке, в каком они в ней стоят.
fn article_media(rich: &tl::types::RichMessage, article: &Article) -> Vec<Media> {
    let photos = rich.photos.iter().cloned().map(Photo::from_raw);
    let mut found: HashMap<i64, Media> = photos.map(|p| (p.id(), Media::Photo(p))).collect();
    for document in &rich.documents {
        let document = Document::from_raw_media(tl::types::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video: false,
            round: false,
            voice: false,
            document: Some(document.clone()),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        });
        found.insert(document.id(), Media::Document(document));
    }
    let order = article.media.iter();
    order.filter_map(|id| found.remove(id)).collect()
}

/// Название файла. У песни — исполнитель и название, у видео показываем кадр, а не имя.
fn file_name(media: &Media) -> Option<String> {
    let Media::Document(doc) = media else {
        return None;
    };
    if doc.mime_type().unwrap_or_default().starts_with("video/") {
        return None;
    }
    let song = doc.audio_title().filter(|t| !t.trim().is_empty());
    let name = match (song, doc.performer().filter(|p| !p.trim().is_empty())) {
        (Some(title), Some(performer)) => format!("{performer} — {title}"),
        (Some(title), None) => title.to_owned(),
        (None, _) => doc.name()?.to_owned(),
    };
    (!name.trim().is_empty()).then_some(name)
}

/// `None` для служебных сообщений («канал переименован») и пустых постов.
fn to_post(message: &Message) -> Option<Post> {
    if message.action().is_some() {
        return None;
    }
    let (text, _) = content(message);
    let mut media = message.media().and_then(|m| media_kind(&m));
    // В статье могут быть одни картинки: они загрузятся вместе с оформлением.
    if text.is_empty() && message.rich_message().is_some() {
        media = media.or(Some(MediaKind::Other));
    }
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

/// `None` для служебных сообщений и картинок без подписи: пересказывать в них нечего.
fn to_chat_message(message: &Message) -> Option<ChatMessage> {
    let (text, _) = content(message);
    if message.action().is_some() || text.is_empty() {
        return None;
    }
    Some(ChatMessage {
        message_id: message.id(),
        author: message.sender_id().and_then(|id| id.bare_id()),
        reply_to: message.reply_to_message_id(),
        posted_at: DateTime::from_timestamp(message.date().as_second(), 0)?,
        text,
    })
}

fn hidden_links(message: &Message) -> Vec<String> {
    let (_, entities) = content(message);
    urls(&entities).chain(button_urls(message)).collect()
}

fn urls(entities: &[Entity]) -> impl Iterator<Item = String> {
    entities.iter().filter_map(|e| e.url.clone())
}

fn button_urls(message: &Message) -> impl Iterator<Item = String> + use<> {
    buttons(message).into_iter().flatten().map(|b| b.url)
}

/// Кнопки со ссылками под постом, по рядам. Остальные кнопки работают только в Telegram.
fn buttons(message: &Message) -> Vec<Vec<Button>> {
    let rows = match message.reply_markup() {
        Some(tl::enums::ReplyMarkup::ReplyInlineMarkup(markup)) => markup.rows,
        _ => Vec::new(),
    };
    rows.into_iter()
        .map(|tl::enums::KeyboardInlineButtonRow::Row(row)| {
            row.buttons
                .into_iter()
                .filter_map(
                    |tl::enums::KeyboardInlineButton::Button(button)| match button.r#type {
                        tl::enums::InlineButtonType::Url(link) => Some(Button {
                            text: button.text,
                            url: link.url,
                        }),
                        _ => None,
                    },
                )
                .collect::<Vec<_>>()
        })
        .filter(|row| !row.is_empty())
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_moves_with_the_trimmed_text() {
        let bold = |offset, length| Entity {
            kind: "bold",
            offset,
            length,
            url: None,
        };
        // Эмодзи занимает две единицы UTF-16, перенос строки в начале — одну.
        let (text, entities) = trimmed("\n🔥 Жар \n\n", vec![bold(0, 3), bold(4, 9), bold(9, 1)]);
        assert_eq!(text, "🔥 Жар");
        assert_eq!(entities, [bold(0, 2), bold(3, 3)]);
    }
}
