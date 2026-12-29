//! Bot API. Закреплённое сообщение чата служит ячейкой с одним файлом:
//! бот может найти его в любой момент, не храня историю.

use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

pub const TELEGRAM: &str = "https://api.telegram.org";
/// Сколько Telegram держит запрос getUpdates открытым.
const POLL_SECS: u64 = 25;

pub struct Bot {
    http: reqwest::Client,
    base: String,
    token: String,
}

#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("Telegram ответил: {description}")]
    Refused {
        code: i32,
        description: String,
        retry_after: Option<u64>,
    },
    #[error("нет связи с Telegram: {0}")]
    Network(reqwest::Error),
}

impl From<reqwest::Error> for BotError {
    fn from(error: reqwest::Error) -> Self {
        // В адресе запроса стоит токен бота, в журнал он попасть не должен.
        Self::Network(error.without_url())
    }
}

#[derive(Deserialize)]
struct Answer<T> {
    result: Option<T>,
    #[serde(default)]
    error_code: i32,
    #[serde(default)]
    description: String,
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
}

#[derive(Deserialize)]
struct Chat {
    pinned_message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    message_id: i64,
    document: Option<Document>,
}

#[derive(Deserialize)]
struct Document {
    file_id: String,
    file_unique_id: String,
    file_name: Option<String>,
}

pub struct Pinned {
    message_id: i64,
    file_id: String,
    /// Меняется вместе с содержимым файла.
    pub version: String,
}

impl Bot {
    pub fn new(base: &str, token: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(POLL_SECS + 20))
                .build()?,
            base: base.to_owned(),
            token: token.trim().to_owned(),
        })
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, form: Form) -> Result<T, BotError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token);
        let answer: Answer<T> = self
            .http
            .post(url)
            .multipart(form)
            .send()
            .await?
            .json()
            .await?;
        answer.result.ok_or(BotError::Refused {
            code: answer.error_code,
            description: answer.description,
            retry_after: answer.parameters.and_then(|p| p.retry_after),
        })
    }

    pub async fn username(&self) -> Result<String, BotError> {
        #[derive(Deserialize)]
        struct Me {
            username: String,
        }
        Ok(self.call::<Me>("getMe", Form::new()).await?.username)
    }

    pub async fn updates(&self, offset: i64) -> Result<Vec<Value>, BotError> {
        let form = Form::new()
            .text("offset", offset.to_string())
            .text("timeout", POLL_SECS.to_string())
            .text("allowed_updates", r#"["message","my_chat_member"]"#);
        self.call("getUpdates", form).await
    }

    /// Кнопка меню в чате с ботом, которая открывает ленту.
    pub async fn set_menu_button(&self, chat: i64, url: &str) -> Result<(), BotError> {
        let button = json!({"type": "web_app", "text": "Лента", "web_app": {"url": url}});
        let form = Form::new()
            .text("chat_id", chat.to_string())
            .text("menu_button", button.to_string());
        self.call::<Value>("setChatMenuButton", form)
            .await
            .map(drop)
    }

    pub async fn pinned(&self, chat: i64, name: &str) -> Result<Option<Pinned>, BotError> {
        let form = Form::new().text("chat_id", chat.to_string());
        let message = self.call::<Chat>("getChat", form).await?.pinned_message;
        Ok(message.and_then(|m| {
            let document = m.document?;
            (document.file_name.as_deref() == Some(name)).then_some(Pinned {
                message_id: m.message_id,
                file_id: document.file_id,
                version: document.file_unique_id,
            })
        }))
    }

    pub async fn download(&self, file: &Pinned) -> Result<Vec<u8>, BotError> {
        self.download_by_id(&file.file_id).await
    }

    pub async fn download_by_id(&self, file_id: &str) -> Result<Vec<u8>, BotError> {
        #[derive(Deserialize)]
        struct File {
            file_path: String,
        }
        let form = Form::new().text("file_id", file_id.to_owned());
        let path = self.call::<File>("getFile", form).await?.file_path;
        let url = format!("{}/file/bot{}/{path}", self.base, self.token);
        let response = self.http.get(url).send().await?.error_for_status()?;
        Ok(response.bytes().await?.to_vec())
    }

    /// Заменяет файл в закреплённом сообщении. Если его нет, создаёт и закрепляет новое.
    pub async fn put(&self, chat: i64, name: &str, bytes: Vec<u8>) -> Result<(), BotError> {
        if let Some(old) = self.pinned(chat, name).await?
            && self
                .replace(chat, old.message_id, name, bytes.clone())
                .await?
                .is_some()
        {
            return Ok(());
        }
        let sent = self.send(chat, name, bytes).await?;
        let form = Form::new()
            .text("chat_id", chat.to_string())
            .text("message_id", sent.message_id.to_string())
            .text("disable_notification", "true");
        self.call::<Value>("pinChatMessage", form).await.map(drop)
    }

    /// Новое сообщение с файлом.
    pub async fn send(&self, chat: i64, name: &str, bytes: Vec<u8>) -> Result<Sent, BotError> {
        let form = Form::new()
            .text("chat_id", chat.to_string())
            .text("disable_notification", "true")
            .part("document", Part::bytes(bytes).file_name(name.to_owned()));
        self.call::<Message>("sendDocument", form)
            .await
            .map(Sent::from)
    }

    /// Меняет файл в своём сообщении. `None`, если его удалили или больше нельзя менять.
    pub async fn replace(
        &self,
        chat: i64,
        message_id: i64,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Option<Sent>, BotError> {
        let form = Form::new()
            .text("chat_id", chat.to_string())
            .text("message_id", message_id.to_string())
            .text("media", r#"{"type":"document","media":"attach://file"}"#)
            .part("file", Part::bytes(bytes).file_name(name.to_owned()));
        match self.call::<Message>("editMessageMedia", form).await {
            Ok(message) => Ok(Some(message.into())),
            Err(BotError::Refused { code: 400, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Файл, который бот выложил.
pub struct Sent {
    pub message_id: i64,
    pub file_id: String,
}

impl From<Message> for Sent {
    fn from(message: Message) -> Self {
        Self {
            message_id: message.message_id,
            file_id: message.document.map(|d| d.file_id).unwrap_or_default(),
        }
    }
}
