//! Подставной Bot API: чаты с закреплёнными файлами в памяти. Нужен тестам и проверке
//! страницы без настоящего бота: `cargo run -p phone --example fake_telegram`.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

#[derive(Default)]
struct Telegram {
    files: Vec<(String, Bytes)>,
    /// Чат → сообщение → номер файла.
    messages: HashMap<String, Vec<usize>>,
    pinned: HashMap<String, usize>,
    sent: usize,
    edits_broken: bool,
}

type Shared = Arc<Mutex<Telegram>>;

pub struct Fake {
    pub base: String,
    state: Shared,
}

impl Fake {
    pub async fn start() -> Self {
        let state = Shared::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(axum::serve(listener, router(state.clone())).into_future());
        Self { base, state }
    }

    pub fn sent(&self) -> usize {
        self.state.lock().unwrap().sent
    }

    pub fn break_edits(&self) {
        self.state.lock().unwrap().edits_broken = true;
    }
}

fn router(state: Shared) -> Router {
    Router::new()
        .fallback(handle)
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

async fn handle(State(state): State<Shared>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let mut response = if let Some(file) = path.strip_prefix("/file/") {
        let index = file
            .rsplit('/')
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        let state = state.lock().unwrap();
        match index.and_then(|i| state.files.get(i)) {
            // Как у настоящего: сам файл приходит без разрешения CORS, страница его не прочтёт.
            Some((_, bytes)) => {
                let headers = [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (header::CONTENT_DISPOSITION, "attachment"),
                ];
                return (headers, bytes.clone()).into_response();
            }
            None => StatusCode::NOT_FOUND.into_response(),
        }
    } else {
        let method = path.rsplit('/').next().unwrap_or_default().to_owned();
        let mut fields = HashMap::new();
        let mut upload = None;
        if let Ok(mut form) = Multipart::from_request(request, &()).await {
            while let Ok(Some(field)) = form.next_field().await {
                let name = field.name().unwrap_or_default().to_owned();
                match field.file_name().map(str::to_owned) {
                    Some(file) => upload = Some((file, field.bytes().await.unwrap())),
                    None => {
                        fields.insert(name, field.text().await.unwrap());
                    }
                }
            }
        }
        match call(&mut state.lock().unwrap(), &method, &fields, upload) {
            Ok(result) => axum::Json(json!({"ok": true, "result": result})).into_response(),
            Err(text) => {
                let body = json!({"ok": false, "error_code": 400, "description": text});
                (StatusCode::BAD_REQUEST, axum::Json(body)).into_response()
            }
        }
    };
    let any = header::HeaderValue::from_static("*");
    response
        .headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, any);
    response
}

fn call(
    tg: &mut Telegram,
    method: &str,
    fields: &HashMap<String, String>,
    upload: Option<(String, Bytes)>,
) -> Result<Value, &'static str> {
    let chat = fields.get("chat_id").cloned().unwrap_or_default();
    let message_id = || {
        fields
            .get("message_id")
            .and_then(|m| m.parse::<usize>().ok())
    };
    match method {
        "getMe" => Ok(json!({"username": "fake_bot"})),
        "setChatMenuButton" => Ok(json!(true)),
        "getChat" => Ok(match tg.pinned.get(&chat) {
            Some(&id) => json!({"pinned_message": message(tg, &chat, id)}),
            None => json!({}),
        }),
        "getFile" => Ok(json!({"file_path": format!("documents/{}", fields["file_id"])})),
        "sendDocument" => {
            tg.files.push(upload.ok_or("no file")?);
            tg.sent += 1;
            let file = tg.files.len() - 1;
            let messages = tg.messages.entry(chat.clone()).or_default();
            messages.push(file);
            let id = messages.len() - 1;
            Ok(message(tg, &chat, id))
        }
        "editMessageMedia" => {
            if tg.edits_broken {
                return Err("Bad Request: message can't be edited");
            }
            let id = message_id().ok_or("no message")?;
            tg.files.push(upload.ok_or("no file")?);
            let file = tg.files.len() - 1;
            tg.messages.get_mut(&chat).ok_or("no chat")?[id] = file;
            Ok(message(tg, &chat, id))
        }
        "pinChatMessage" => {
            tg.pinned.insert(chat, message_id().ok_or("no message")?);
            Ok(json!(true))
        }
        _ => Err("unknown method"),
    }
}

fn message(tg: &Telegram, chat: &str, id: usize) -> Value {
    let file = tg.messages[chat][id];
    json!({"message_id": id, "document": {
        "file_id": file.to_string(),
        "file_unique_id": format!("u{file}"),
        "file_name": tg.files[file].0,
    }})
}

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8095")
        .await
        .unwrap();
    println!("http://127.0.0.1:8095");
    axum::serve(listener, router(Shared::default()))
        .await
        .unwrap();
}
