//! Признаки рекламы.

use std::sync::LazyLock;

use regex::Regex;

struct Sign {
    code: &'static str,
    pattern: Regex,
}

/// Маркировка, которую требует закон: такой пост сразу уходит в мусорку. Остальные признаки
/// лишь намекают на рекламу, поэтому такие посты остаются в ленте с пометкой.
pub const MARKED: [&str; 3] = ["erid", "label", "advertiser"];

static SIGNS: LazyLock<Vec<Sign>> = LazyLock::new(|| {
    [
        ("erid", r"(?i)\berid\b\s*[:=\-–]?\s*[a-z0-9]{6,}"),
        (
            "label",
            r"(?im)#реклама\b|\bна правах рекламы\b|\bрекламный пост\b|^\W*реклама\W*$|\bпартн[её]рский (?:пост|материал)\b",
        ),
        (
            "advertiser",
            r"(?i)\bреклам(?:а|одатель)\b[\s.:,–—-]*(?:ООО|ИП|АО|ПАО|НКО|АНО)\b",
        ),
        ("promo", r"(?i)\bпромо-?код"),
        (
            "betting",
            r"(?i)\bфриб[еэ]т|\bfreebet|\b1x(?:bet|бет)|\bбонус\w* за (?:регистрацию|депозит)",
        ),
        (
            "offer",
            r"(?i)\bскидк\w*\s+(?:до\s+)?\d+\s*%|\bуспей(?:те)?\s+(?:купить|заказать|забрать|записаться|оформить)\b|\bостав(?:ь|ьте|ляйте)\s+заявку\b|\bбесплатн\w+\s+(?:\w+\s+)?(?:вебинар|интенсив|марафон|мастер-класс|консультаци|урок)",
        ),
    ]
    .into_iter()
    .map(|(code, pattern)| Sign {
        code,
        pattern: Regex::new(pattern).expect("шаблон записан верно"),
    })
    .collect()
});

pub fn signs(text: &str, links: &[String]) -> Vec<&'static str> {
    SIGNS
        .iter()
        .filter(|sign| {
            sign.pattern.is_match(text)
                || (sign.code == "erid" && links.iter().any(|l| sign.pattern.is_match(l)))
        })
        .map(|sign| sign.code)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_marked_ads() {
        for (text, expected) in [
            ("Курсы Rust со скидкой. erid: 2VtzqwXyZab", vec!["erid"]),
            (
                "Подробнее https://shop.ru/?a=1&erid=LjN8K1234",
                vec!["erid"],
            ),
            ("Новый банк\n\n#реклама", vec!["label"]),
            ("Реклама\nЛучшие кроссовки", vec!["label"]),
            ("Реклама. ООО «Ромашка», ИНН 7700000000", vec!["advertiser"]),
            ("Рекламодатель: ИП Иванов", vec!["advertiser"]),
            ("Заказывайте, промокод RUST даёт 20%", vec!["promo"]),
            ("Забирай фрибет 5000", vec!["betting"]),
            ("Только сегодня скидка до 40% на курс", vec!["offer"]),
            ("Приходите на бесплатный онлайн вебинар", vec!["offer"]),
            (
                "Успейте записаться, оставьте заявку на сайте",
                vec!["offer"],
            ),
        ] {
            assert_eq!(signs(text, &[]), expected, "{text}");
        }
        let hidden = ["https://shop.ru/?erid=LjN8K1234".to_owned()];
        assert_eq!(signs("Просто текст", &hidden), ["erid"]);
    }

    #[test]
    fn news_about_ads_are_not_ads() {
        for text in [
            "Госдума обсудила закон о рекламе в Telegram",
            "Реклама в метро подорожала на 20%",
            "Рынок рекламы вырос. ООО «Яндекс» отчиталось о прибыли",
            "Период: с 1 по 5 января",
            "Бесплатные школьные обеды продлили до лета",
            "Скидка на нефть Urals сократилась",
            "Как работает токен erid и зачем он нужен",
        ] {
            assert!(
                signs(text, &[]).is_empty(),
                "{text}: {:?}",
                signs(text, &[])
            );
        }
    }
}
