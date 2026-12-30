//! Языковая модель, запущенная на этом же компьютере в программе oMLX.

use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(180);
const MAX_TOKENS: u32 = 8000;

pub struct Omlx {
    http: reqwest::Client,
    base: String,
    key: String,
    model: String,
}

impl Omlx {
    pub fn new(base: String, key: String, model: String) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder().timeout(TIMEOUT).build()?,
            base,
            key,
            model,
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
    pub async fn loaded(&self) -> anyhow::Result<bool> {
        let url = format!("{}/v1/models/status", self.base);
        let status = self.send(self.http.get(url)).await?;
        let models = status["models"].as_array().context("нет списка моделей")?;
        let model = models
            .iter()
            .find(|m| m["id"] == *self.model)
            .with_context(|| format!("в oMLX нет модели {}", self.model))?;
        Ok(model["loaded"] == true)
    }

    pub async fn unload(&self) -> anyhow::Result<()> {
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
