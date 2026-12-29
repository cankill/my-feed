//! Первое подключение: какой канал использовать и какой код ввести на телефоне.

use anyhow::bail;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use crate::bot::Bot;

/// Всё, что нужно телефону. Кто получит этот код, увидит ленту и сможет писать от имени бота.
pub fn phone_code(token: &str, key: &str, channel: i64, owner: i64) -> String {
    let settings = json!({
        "token": token.trim(), "key": key.trim(), "channel": channel, "owner": owner,
    });
    URL_SAFE_NO_PAD.encode(settings.to_string())
}

/// Ждёт, пока владелец добавит бота в канал и напишет ему. Возвращает ID канала.
pub async fn wait_for_channel(bot: &Bot, owner: i64) -> anyhow::Result<i64> {
    let (mut offset, mut channel, mut started) = (0, None, false);
    loop {
        for update in bot.updates(offset).await? {
            offset = update["update_id"].as_i64().unwrap_or(offset) + 1;
            // Не выходим: Telegram пришлёт новое событие, когда владелец всё поправит.
            match added_to_channel(&update, owner) {
                Ok(Some(id)) => {
                    println!("Канал найден.");
                    channel = Some(id);
                }
                Ok(None) => {}
                Err(problem) => println!("{problem}"),
            }
            if wrote_in_private(&update, owner) && !started {
                println!("Сообщение боту получено.");
                started = true;
            }
        }
        if let (Some(channel), true) = (channel, started) {
            return Ok(channel);
        }
    }
}

/// Чужие приглашения не считаем: добавить бота в свой канал может кто угодно.
fn added_to_channel(update: &Value, owner: i64) -> anyhow::Result<Option<i64>> {
    let event = &update["my_chat_member"];
    let member = &event["new_chat_member"];
    if event["chat"]["type"] != "channel"
        || event["from"]["id"] != owner
        || member["status"] != "administrator"
    {
        return Ok(None);
    }
    if !event["chat"]["username"].is_null() {
        bail!("Это открытый канал. Создайте закрытый и добавьте бота туда.");
    }
    if member["can_post_messages"] != true || member["can_edit_messages"] != true {
        bail!("Боту не хватает прав: разрешите ему публиковать и изменять сообщения.");
    }
    Ok(event["chat"]["id"].as_i64())
}

fn wrote_in_private(update: &Value, owner: i64) -> bool {
    let message = &update["message"];
    message["chat"]["type"] == "private" && message["from"]["id"] == owner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(from: i64, can_edit: bool, username: Option<&str>) -> Value {
        json!({"update_id": 1, "my_chat_member": {
            "chat": {"id": -1005, "type": "channel", "username": username},
            "from": {"id": from},
            "new_chat_member": {"status": "administrator",
                "can_post_messages": true, "can_edit_messages": can_edit},
        }})
    }

    #[test]
    fn only_the_owners_private_channel_is_accepted() {
        assert_eq!(
            added_to_channel(&added(42, true, None), 42).unwrap(),
            Some(-1005)
        );
        assert_eq!(added_to_channel(&added(43, true, None), 42).unwrap(), None);
        assert!(added_to_channel(&added(42, false, None), 42).is_err());
        assert!(added_to_channel(&added(42, true, Some("open")), 42).is_err());
        assert_eq!(
            added_to_channel(&json!({"update_id": 1}), 42).unwrap(),
            None
        );
    }

    #[test]
    fn code_holds_all_settings() {
        let bytes = URL_SAFE_NO_PAD
            .decode(phone_code("1:t", "k", -1005, 42))
            .unwrap();
        let settings: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            settings,
            json!({"token": "1:t", "key": "k", "channel": -1005, "owner": 42})
        );
    }
}
