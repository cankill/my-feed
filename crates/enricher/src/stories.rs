//! Поиск постов об одной и той же новости.
//!
//! Пост превращается в набор основ слов. Чем реже слово встречается в ленте, тем больше
//! его вес: имя или число говорит о новости больше, чем «сегодня» или «сообщили».
//! Близость двух постов — косинус между такими наборами. Всё считается локально.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, TimeDelta, Utc};
use regex::Regex;
use rust_stemmers::{Algorithm, Stemmer};

/// Одну новость публикуют в эти сроки. Позже похожий текст — уже другая новость.
pub const WINDOW: TimeDelta = TimeDelta::hours(48);
const SIMILAR: f64 = 0.5;
/// В коротком посте случайное совпадение пары слов весит слишком много.
const MIN_WORDS: usize = 8;
const MIN_WORDS_IDENTICAL: usize = 4;
/// Строка из стольких постов одного канала — подпись канала, а не новость.
const FOOTER_REPEATS: usize = 3;
/// С этой доли общих слов два поста стоит сравнить внимательнее.
const NEAR: f64 = 0.12;
/// Сколько похожих постов сравнивать с одним.
const MAX_NEAR: usize = 5;
const MIN_WORDS_NEAR: usize = 4;

pub struct Doc {
    pub id: i64,
    pub channel_id: i64,
    pub posted_at: DateTime<Utc>,
    pub text: String,
    pub story_id: Option<i64>,
    /// Пост уже обработан раньше или на него ссылаются другие: его новость не меняем.
    pub settled: bool,
}

struct Words {
    all: String,
    count: usize,
    unique: HashSet<String>,
}

static NOISE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://\S+|\bt\.me/\S+|@\w+").expect("шаблон записан верно"));

fn stems(text: &str) -> impl Iterator<Item = String> {
    static RU: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::Russian));
    static EN: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::English));
    let clean = NOISE
        .replace_all(text, " ")
        .to_lowercase()
        .replace('ё', "е");
    clean
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2 || w.starts_with(|c: char| c.is_ascii_digit()))
        .map(|w| match w.is_ascii() {
            true => EN.stem(w).into_owned(),
            false => RU.stem(w).into_owned(),
        })
        .collect::<Vec<_>>()
        .into_iter()
}

fn line_key(line: &str) -> String {
    stems(line).collect::<Vec<_>>().join(" ")
}

/// Возвращает новые связи: какой пост к какой новости относится.
/// `docs` должны идти от старых к новым.
pub fn link(docs: &[Doc]) -> HashMap<i64, i64> {
    let words = to_words(docs);
    let weights = weights(&words);
    let norms: Vec<f64> = words
        .iter()
        .map(|w| {
            w.unique
                .iter()
                .map(|s| weights[s.as_str()].powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .collect();

    // Для каждого слова — в каких постах оно есть. Так сравниваем только посты с общими словами.
    let mut index: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, w) in words.iter().enumerate() {
        for stem in &w.unique {
            index.entry(stem).or_default().push(i);
        }
    }

    let mut story: Vec<i64> = docs.iter().map(|d| d.story_id.unwrap_or(d.id)).collect();
    let mut links = HashMap::new();
    for (i, doc) in docs.iter().enumerate().filter(|(_, d)| !d.settled) {
        let mut shared: HashMap<usize, f64> = HashMap::new();
        for stem in &words[i].unique {
            let weight = weights[stem.as_str()].powi(2);
            for &j in &index[stem.as_str()] {
                // Незакреплённые посты новее нашего сами присоединятся к нему.
                if (j < i || docs[j].settled) && j != i {
                    *shared.entry(j).or_default() += weight;
                }
            }
        }
        let best = shared
            .into_iter()
            .filter(|&(j, _)| (doc.posted_at - docs[j].posted_at).abs() <= WINDOW)
            .map(|(j, dot)| {
                let identical =
                    words[i].all == words[j].all && words[i].count >= MIN_WORDS_IDENTICAL;
                let comparable = doc.channel_id != docs[j].channel_id
                    && words[i].unique.len().min(words[j].unique.len()) >= MIN_WORDS;
                let score = match (identical, comparable) {
                    (true, _) => 1.0,
                    (_, true) => dot / (norms[i] * norms[j]),
                    _ => 0.0,
                };
                (j, score)
            })
            // При равенстве берём более ранний пост, чтобы результат не зависел от порядка обхода.
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        // Без текстов: по этим числам подбирается порог SIMILAR.
        if let Some((j, score)) = best {
            tracing::debug!(post = doc.id, nearest = docs[j].id, "близость {score:.2}");
            if score >= SIMILAR {
                story[i] = story[j];
                links.insert(doc.id, story[j]);
            }
        }
    }
    links
}

/// Похожие посты других каналов, самые близкие первыми: для каждого незакреплённого поста —
/// номера в `docs`. Долю общих слов считаем от более короткого поста, иначе краткий пересказ
/// не похож на подробную новость. Каждая пара встречается один раз.
pub fn nearest(docs: &[Doc]) -> Vec<(usize, Vec<usize>)> {
    let words = to_words(docs);
    let weights = weights(&words);
    let weight = |stem: &String| weights[stem.as_str()].powi(2);
    let sizes: Vec<f64> = words
        .iter()
        .map(|w| w.unique.iter().map(weight).sum())
        .collect();
    let near = |i: usize| {
        let mut found: Vec<(usize, f64)> = (0..docs.len())
            .filter(|&j| j < i || docs[j].settled)
            .filter(|&j| docs[j].channel_id != docs[i].channel_id)
            .filter(|&j| (docs[i].posted_at - docs[j].posted_at).abs() <= WINDOW)
            .filter(|&j| words[i].unique.len().min(words[j].unique.len()) >= MIN_WORDS_NEAR)
            .map(|j| {
                let shared: f64 = words[i]
                    .unique
                    .intersection(&words[j].unique)
                    .map(weight)
                    .sum();
                (j, shared / sizes[i].min(sizes[j]))
            })
            .filter(|&(_, score)| score >= NEAR)
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        found.truncate(MAX_NEAR);
        found.into_iter().map(|(j, _)| j).collect()
    };
    (0..docs.len())
        .filter(|&i| !docs[i].settled)
        .map(|i| (i, near(i)))
        .collect()
}

fn to_words(docs: &[Doc]) -> Vec<Words> {
    let mut repeats: HashMap<(i64, String), usize> = HashMap::new();
    for doc in docs {
        let lines: HashSet<String> = doc.text.lines().map(line_key).collect();
        for line in lines {
            *repeats.entry((doc.channel_id, line)).or_default() += 1;
        }
    }
    docs.iter()
        .map(|doc| {
            let lines: Vec<String> = doc.text.lines().map(line_key).collect();
            let all = lines.join(" ");
            let unique = lines
                .into_iter()
                .filter(|line| repeats[&(doc.channel_id, line.clone())] < FOOTER_REPEATS)
                .flat_map(|line| line.split(' ').map(str::to_owned).collect::<Vec<_>>())
                .filter(|stem| !stem.is_empty())
                .collect();
            Words {
                count: all.split_whitespace().count(),
                all,
                unique,
            }
        })
        .collect()
}

fn weights(words: &[Words]) -> HashMap<&str, f64> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for stem in words.iter().flat_map(|w| &w.unique) {
        *seen.entry(stem).or_default() += 1;
    }
    let total = words.len() as f64;
    seen.into_iter()
        .map(|(stem, n)| (stem, (1.0 + total / n as f64).ln()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (канал, час, текст); id — порядковый номер с единицы.
    fn docs(posts: &[(i64, i64, &str)]) -> Vec<Doc> {
        posts
            .iter()
            .zip(1..)
            .map(|(&(channel_id, hour, text), id)| Doc {
                id,
                channel_id,
                posted_at: DateTime::from_timestamp(1_800_000_000 + hour * 3600, 0).unwrap(),
                text: text.into(),
                story_id: None,
                settled: false,
            })
            .collect()
    }

    const BANK: &str = "Центробанк снизил ключевую ставку до 14,5% годовых. Следующее заседание совета директоров пройдёт 13 февраля.";
    const BANK_RETOLD: &str = "⚡️ ЦБ снизил ключевую ставку до 14,5%. Следующее заседание совета директоров назначено на 13 февраля";
    const RUST: &str = "Вышел Rust 1.100: стабилизировали новые методы итераторов, ускорили сборку и улучшили сообщения компилятора об ошибках.";
    const SPACE: &str = "SpaceX запустила корабль Starship с новым теплозащитным экраном, ускоритель успешно вернулся на стартовый стол.";
    const PHONE: &str = "Samsung представила складной смартфон с тремя экранами, продажи в Корее начнутся в январе по цене 2400 долларов.";
    const STRIKE: &str = "Пилоты Lufthansa объявили забастовку на два дня, авиакомпания отменит больше восьмисот рейсов из Франкфурта и Мюнхена.";

    #[test]
    fn retold_news_from_other_channels_is_one_story() {
        let docs = docs(&[
            (1, 0, BANK),
            (2, 1, RUST),
            (3, 1, SPACE),
            (2, 2, BANK_RETOLD),
            (3, 3, BANK),
            (1, 4, PHONE),
            (2, 5, STRIKE),
        ]);
        assert_eq!(link(&docs), HashMap::from([(4, 1), (5, 1)]));
    }

    #[test]
    fn same_topic_but_different_news_stays_apart() {
        let docs = docs(&[
            (
                1,
                0,
                "Центробанк снизил ключевую ставку до 14,5% годовых, решение приняли на заседании совета директоров.",
            ),
            (
                2,
                1,
                "Сбербанк после решения Центробанка по ставке понизил проценты по вкладам для пенсионеров и студентов.",
            ),
            (
                3,
                2,
                "Вышел Rust 1.100: стабилизировали методы итераторов и ускорили сборку больших проектов.",
            ),
            (
                1,
                3,
                "Разработчики Rust рассказали, как готовят новый сборщик ссылок для Windows и когда его включат.",
            ),
            (2, 4, SPACE),
        ]);
        assert!(link(&docs).is_empty());
    }

    #[test]
    fn old_news_and_short_posts_are_not_glued() {
        let late = docs(&[(1, 0, BANK), (2, 49, BANK)]);
        assert!(link(&late).is_empty());
        let short = docs(&[
            (1, 0, "Доброе утро!"),
            (2, 1, "Доброе утро!"),
            (3, 2, "Всем доброе утро"),
        ]);
        assert!(link(&short).is_empty());
    }

    #[test]
    fn channel_footer_does_not_make_posts_similar() {
        let footer = "Подписывайтесь на канал Технологии будущего, читайте нас на сайте и делитесь новостями с друзьями";
        let texts = [RUST, SPACE, PHONE, STRIKE].map(|t| format!("{t}\n\n{footer}"));
        // Сосед один раз репостнул запись вместе с подписью.
        let mut posts: Vec<_> = texts
            .iter()
            .zip(0..)
            .map(|(t, h)| (1, h, t.as_str()))
            .collect();
        posts.push((2, 5, &texts[1]));
        assert_eq!(link(&docs(&posts)), HashMap::from([(5, 2)]));
    }

    #[test]
    fn same_channel_glues_only_identical_posts() {
        let docs = docs(&[(1, 0, BANK), (1, 1, BANK_RETOLD), (1, 2, BANK)]);
        assert_eq!(link(&docs), HashMap::from([(3, 1)]));
    }

    #[test]
    fn later_post_joins_the_known_story() {
        let mut docs = docs(&[
            (1, 0, BANK),
            (2, 1, BANK_RETOLD),
            (2, 1, RUST),
            (3, 2, BANK_RETOLD),
        ]);
        docs[0].settled = true;
        docs[1].settled = true;
        docs[1].story_id = Some(1);
        assert_eq!(link(&docs), HashMap::from([(4, 1)]));
    }
}
