//! Языковая модель, запущенная на этом же компьютере в программе oMLX.

use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};
use tokio::sync::Mutex;

const TIMEOUT: Duration = Duration::from_secs(180);
const MAX_TOKENS: u32 = 8000;

pub struct Omlx {
    http: reqwest::Client,
    base: String,
    key: String,
    model: String,
    /// Была ли модель в памяти до нашего первого вопроса. `None` — мы её ещё не трогали.
    was_loaded: Mutex<Option<bool>>,
}

impl Omlx {
    pub fn new(base: String, key: String, model: String) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder().timeout(TIMEOUT).build()?,
            base,
            key,
            model,
            was_loaded: Mutex::default(),
        })
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        let response = request
            .bearer_auth(&self.key)
            .send()
            .await
            .context("oMLX не отвечает")?;
        let status = response.status();
        if !status.is_success() {
            bail!("oMLX ответила ошибкой {status}");
        }
        Ok(response.json().await?)
    }

    /// Загружена ли модель в память.
    async fn loaded(&self) -> anyhow::Result<bool> {
        let url = format!("{}/v1/models/status", self.base);
        let status = self.send(self.http.get(url)).await?;
        let models = status["models"].as_array().context("нет списка моделей")?;
        let model = models
            .iter()
            .find(|m| m["id"] == *self.model)
            .with_context(|| format!("в oMLX нет модели {}", self.model))?;
        Ok(model["loaded"] == true)
    }

    /// Модель занимает много памяти. Если до нас её никто не загрузил, после себя выгружаем.
    pub async fn release(&self) -> anyhow::Result<()> {
        if self.was_loaded.lock().await.take() != Some(false) {
            return Ok(());
        }
        let url = format!("{}/v1/models/{}/unload", self.base, self.model);
        let request = self.http.post(url).bearer_auth(&self.key);
        let status = request.send().await.context("oMLX не отвечает")?.status();
        // 400 значит, что модель и так не загружена.
        if !status.is_success() && status != reqwest::StatusCode::BAD_REQUEST {
            bail!("oMLX ответила ошибкой {status}");
        }
        Ok(())
    }

    /// `None`, если ответ не поместился целиком.
    pub async fn ask(&self, system: &str, user: &str) -> anyhow::Result<Option<String>> {
        {
            let mut was_loaded = self.was_loaded.lock().await;
            if was_loaded.is_none() {
                *was_loaded = Some(self.loaded().await?);
            }
        }
        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "temperature": 0.2,
            "max_tokens": MAX_TOKENS,
            "chat_template_kwargs": {"enable_thinking": false},
        });
        let url = format!("{}/v1/chat/completions", self.base);
        let answer = self.send(self.http.post(url).json(&body)).await?;
        let choice = &answer["choices"][0];
        if choice["finish_reason"] == "length" {
            return Ok(None);
        }
        Ok(choice["message"]["content"].as_str().map(str::to_owned))
    }
}

#[cfg(test)]
pub use tests::fake;

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::{Request, State};
    use axum::{Json, Router};

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;
    type Answer = fn(&str) -> String;

    /// Подставная oMLX: отвечает заданной функцией и запоминает обращения.
    pub async fn fake(loaded: bool, answer: Answer) -> (Omlx, Log) {
        async fn handle(
            State((loaded, answer, log)): State<(bool, Answer, Log)>,
            request: Request,
        ) -> Json<Value> {
            let path = request.uri().path().to_owned();
            assert_eq!(request.headers()["authorization"], "Bearer key");
            if path.ends_with("/status") {
                return Json(json!({"models": [{"id": "m", "loaded": loaded}]}));
            }
            log.lock().unwrap().push(path.clone());
            if path.ends_with("/unload") {
                return Json(json!({"status": "ok"}));
            }
            let body = axum::body::to_bytes(request.into_body(), 1 << 20)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let answer = answer(body["messages"][1]["content"].as_str().unwrap());
            Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": answer}}]}))
        }
        let log = Log::default();
        let app = Router::new()
            .fallback(handle)
            .with_state((loaded, answer, log.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(axum::serve(listener, app).into_future());
        (Omlx::new(base, "key".into(), "m".into()).unwrap(), log)
    }
}
