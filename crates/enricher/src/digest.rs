//! Дайджесты: посты со ссылками на прошлые сообщения своего же канала.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

/// Одна ссылка на своё сообщение бывает и в обычной новости: «раньше мы писали».
const MIN_LINKS: usize = 2;

static MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    // Между каналом и номером сообщения может стоять номер темы.
    Regex::new(r"(?i)\b(?:t|telegram)\.(?:me|dog)/(?:s/)?(c/\d+|[a-z]\w{3,})/(?:\d+/)?(\d+)\b")
        .expect("шаблон записан верно")
});

/// `links` — скрытые ссылки, видимые записаны прямо в тексте.
pub fn is_digest(text: &str, links: &[String], channel_id: i64, username: Option<&str>) -> bool {
    let private = format!("c/{channel_id}");
    let own: HashSet<&str> = std::iter::once(text)
        .chain(links.iter().map(String::as_str))
        .flat_map(|t| MESSAGE.captures_iter(t))
        .filter_map(|found| Some((found.get(1)?.as_str(), found.get(2)?.as_str())))
        .filter(|(channel, _)| {
            channel.eq_ignore_ascii_case(&private)
                || username.is_some_and(|name| channel.eq_ignore_ascii_case(name))
        })
        .map(|(_, message)| message)
        .collect();
    own.len() >= MIN_LINKS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_links_to_its_own_channel() {
        let digest = |text: &str, links: &[&str]| {
            let links: Vec<String> = links.iter().map(|l| (*l).to_owned()).collect();
            is_digest(text, &links, 77, Some("Rust_news"))
        };
        assert!(digest(
            "За неделю",
            &[
                "https://t.me/rust_news/1",
                "https://t.me/Rust_News/2?single"
            ]
        ));
        assert!(digest(
            "Раз t.me/rust_news/1, два http://telegram.me/s/rust_news/2",
            &[]
        ));
        assert!(digest(
            "Раз https://t.me/rust_news/1",
            &["https://t.me/c/77/5/2"]
        ));

        for (text, links) in [
            // Одно сообщение, пусть и дважды.
            (
                "Мы писали: t.me/rust_news/1",
                vec!["https://t.me/rust_news/1"],
            ),
            // Чужие каналы, похожее имя, ссылки на сам канал.
            (
                "Обзор",
                vec!["https://t.me/other/1", "https://t.me/other/2"],
            ),
            (
                "Обзор",
                vec!["https://t.me/rust_news_ru/1", "https://t.me/rust_news_ru/2"],
            ),
            (
                "Обзор",
                vec!["https://t.me/c/770/1", "https://t.me/c/770/2"],
            ),
            (
                "Подписаться",
                vec!["https://t.me/rust_news", "https://t.me/rust_news?boost"],
            ),
            ("Без ссылок", vec![]),
        ] {
            assert!(!digest(text, &links), "{text} {links:?}");
        }
        assert!(!is_digest(
            "t.me/rust_news/1 t.me/rust_news/2",
            &[],
            77,
            None
        ));
    }
}
