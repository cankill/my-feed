//! Разметка на время перевода. Куски текста обозначаются метками `<x1>…</x1>`, модель
//! переставляет их вместе со словами, а мы по меткам восстанавливаем разметку.
//!
//! Отступы в Telegram считаются в единицах UTF-16.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(/?)x(\d+)>").expect("шаблон записан верно"));

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    pub kind: String,
    pub offset: usize,
    pub length: usize,
    /// Остальные поля, например адрес ссылки.
    #[serde(flatten)]
    rest: Map<String, Value>,
}

impl Entity {
    fn end(&self) -> usize {
        self.offset + self.length
    }

    /// Такой текст не переводится: код, адреса, имена.
    fn literal(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "code" | "pre" | "url" | "email" | "phone" | "mention"
        )
    }
}

pub struct Marked {
    pub text: String,
    source: Vec<u16>,
    entities: Vec<Entity>,
    /// Номера кусков, у которых есть метки. Остальные лежат внутри кода и адресов.
    tagged: HashSet<usize>,
}

/// Расставляет метки. Куски, которые пересекаются, но не вложены, теряются: на деле их не бывает.
pub fn mark(text: &str, entities: &[Entity]) -> Marked {
    let source: Vec<u16> = text.encode_utf16().collect();
    let mut entities: Vec<Entity> = entities
        .iter()
        .filter(|e| e.length > 0 && e.end() <= source.len())
        .cloned()
        .collect();
    entities.sort_by_key(|e| (e.offset, usize::MAX - e.length, !e.literal()));

    let mut out = String::new();
    let mut at = 0;
    let mut open: Vec<usize> = Vec::new();
    let mut tagged = HashSet::new();
    let copy = |out: &mut String, at: &mut usize, to: usize| {
        out.push_str(&String::from_utf16_lossy(&source[*at..to]));
        *at = to;
    };
    for (id, entity) in entities.iter().enumerate() {
        while let Some(&last) = open.last()
            && entities[last].end() <= entity.offset
        {
            copy(&mut out, &mut at, entities[last].end());
            out.push_str(&format!("</x{last}>"));
            open.pop();
        }
        if let Some(&last) = open.last()
            && (entities[last].literal() || entities[last].end() < entity.end())
        {
            continue;
        }
        copy(&mut out, &mut at, entity.offset);
        out.push_str(&format!("<x{id}>"));
        open.push(id);
        tagged.insert(id);
    }
    while let Some(last) = open.pop() {
        copy(&mut out, &mut at, entities[last].end());
        out.push_str(&format!("</x{last}>"));
    }
    copy(&mut out, &mut at, source.len());
    Marked {
        text: out,
        source,
        entities,
        tagged,
    }
}

impl Marked {
    /// Собирает перевод. `None`, если модель потеряла или перепутала метки.
    pub fn restore(&self, answer: &str) -> Option<(String, Vec<Entity>)> {
        let (text, entities, seen) = self.build(answer)?;
        (seen == self.tagged.len()).then_some((text, entities))
    }

    /// Собирает перевод с теми метками, которые уцелели. Лишние и непарные убирает.
    pub fn salvage(&self, answer: &str) -> Option<(String, Vec<Entity>)> {
        let tags: Vec<_> = TAG
            .captures_iter(answer)
            .filter_map(|tag| {
                let id = tag[2].parse::<usize>().ok();
                Some((tag.get(0)?.range(), tag[1].is_empty(), id))
            })
            .collect();
        let mut keep = HashSet::new();
        let mut seen = HashSet::new();
        let mut open: Vec<(usize, usize)> = Vec::new();
        for (at, (_, opens, id)) in tags.iter().enumerate() {
            let Some(id) = id.filter(|id| self.tagged.contains(id)) else {
                continue;
            };
            if *opens {
                if !seen.contains(&id) {
                    open.push((id, at));
                }
            } else if let Some(depth) = open.iter().rposition(|(o, _)| *o == id) {
                // Всё, что открыто внутри и не закрыто, отбрасываем.
                keep.extend([open[depth].1, at]);
                open.truncate(depth);
                seen.insert(id);
            }
        }
        let mut clean = String::new();
        let mut from = 0;
        for (at, (range, _, _)) in tags.iter().enumerate() {
            let to = if keep.contains(&at) {
                range.end
            } else {
                range.start
            };
            clean.push_str(&answer[from..to]);
            from = range.end;
        }
        clean.push_str(&answer[from..]);
        let (text, entities, _) = self.build(&clean)?;
        Some((text, entities))
    }

    /// Текст, разметка и число найденных меток. `None`, если метки не складываются.
    fn build(&self, answer: &str) -> Option<(String, Vec<Entity>, usize)> {
        let answer = answer.trim();
        let mut out: Vec<u16> = Vec::new();
        let mut found = Vec::new();
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut seen = HashSet::new();
        let mut at = 0;
        for tag in TAG.captures_iter(answer) {
            let whole = tag.get(0)?;
            out.extend(answer[at..whole.start()].encode_utf16());
            at = whole.end();
            let id: usize = tag[2].parse().ok()?;
            if tag[1].is_empty() {
                if !self.tagged.contains(&id) || !seen.insert(id) {
                    return None;
                }
                open.push((id, out.len()));
                continue;
            }
            let (last, start) = open.pop()?;
            if last != id {
                return None;
            }
            let entity = &self.entities[id];
            if entity.literal() {
                out.truncate(start);
                out.extend(&self.source[entity.offset..entity.end()]);
                // Разметка внутри нетронутого текста остаётся на своих местах.
                found.extend(
                    self.entities
                        .iter()
                        .enumerate()
                        .filter(|(i, e)| {
                            !self.tagged.contains(i)
                                && e.offset >= entity.offset
                                && e.end() <= entity.end()
                        })
                        .map(|(_, e)| Entity {
                            offset: start + e.offset - entity.offset,
                            ..e.clone()
                        }),
                );
            }
            if out.len() > start {
                found.push(Entity {
                    offset: start,
                    length: out.len() - start,
                    ..entity.clone()
                });
            }
        }
        out.extend(answer[at..].encode_utf16());
        if !open.is_empty() {
            return None;
        }
        found.sort_by_key(|e| (e.offset, usize::MAX - e.length));
        Some((String::from_utf16(&out).ok()?, found, seen.len()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entities(value: Value) -> Vec<Entity> {
        serde_json::from_value(value).unwrap()
    }

    /// Что именно размечено.
    fn pieces(text: &str, entities: &[Entity]) -> Vec<(String, String)> {
        let units: Vec<u16> = text.encode_utf16().collect();
        entities
            .iter()
            .map(|e| {
                let piece = String::from_utf16(&units[e.offset..e.end()]).unwrap();
                (e.kind.clone(), piece)
            })
            .collect()
    }

    fn pair(kind: &str, piece: &str) -> (String, String) {
        (kind.into(), piece.into())
    }

    #[test]
    fn markup_moves_with_the_words() {
        // Эмодзи занимает две единицы UTF-16.
        let source = "🔥 Big news: run cargo fix now";
        let marked = mark(
            source,
            &entities(json!([
                {"kind": "bold", "offset": 3, "length": 8},
                {"kind": "link", "offset": 7, "length": 4, "url": "https://a.b"},
                {"kind": "code", "offset": 17, "length": 9},
                {"kind": "italic", "offset": 17, "length": 5},
            ])),
        );
        assert_eq!(
            marked.text,
            "🔥 <x0>Big <x1>news</x1></x0>: run <x2>cargo fix</x2> now"
        );
        let (text, found) = marked
            .restore("🔥 Запустите <x2>карго фикс</x2>: <x0>большие <x1>новости</x1></x0>\n")
            .unwrap();
        assert_eq!(text, "🔥 Запустите cargo fix: большие новости");
        assert_eq!(
            pieces(&text, &found),
            [
                pair("code", "cargo fix"),
                pair("italic", "cargo"),
                pair("bold", "большие новости"),
                pair("link", "новости"),
            ]
        );
        assert_eq!(found[3].rest["url"], "https://a.b");
    }

    #[test]
    fn broken_tags_are_noticed() {
        let marked = mark(
            "Big news",
            &entities(json!([
                {"kind": "bold", "offset": 0, "length": 3},
                {"kind": "italic", "offset": 4, "length": 4},
            ])),
        );
        for answer in [
            "Большие новости",
            "<x0>Большие</x0> новости",
            "<x0>Большие <x1>новости</x0></x1>",
            "<x0>Большие</x0> <x1>новости",
            "<x0>Большие</x0> <x1>новости</x1> <x7>да</x7>",
            "<x0>Большие</x0> <x0>очень</x0> <x1>новости</x1>",
        ] {
            assert!(marked.restore(answer).is_none(), "{answer}");
        }
    }

    #[test]
    fn surviving_tags_are_kept() {
        let marked = mark(
            "Big news",
            &entities(json!([
                {"kind": "bold", "offset": 0, "length": 3},
                {"kind": "italic", "offset": 4, "length": 4},
            ])),
        );
        let (bold, italic) = (pair("bold", "Большие"), pair("italic", "новости"));
        for (answer, expected) in [
            ("Большие новости", vec![]),
            ("<x0>Большие</x0> новости", vec![bold.clone()]),
            ("<x0>Большие</x0> <x1>новости", vec![bold.clone()]),
            ("Большие</x0> <x1>новости</x1>", vec![italic.clone()]),
            (
                "<x0>Большие <x1></x0>новости</x1>",
                vec![pair("bold", "Большие ")],
            ),
            (
                "<x7><x0>Большие</x0></x7> <x1>новости</x1>",
                vec![bold.clone(), italic],
            ),
            ("<x0>Большие</x0> <x0>новости</x0>", vec![bold]),
        ] {
            let (text, found) = marked.salvage(answer).unwrap();
            assert_eq!(text, "Большие новости", "{answer}");
            assert_eq!(pieces(&text, &found), expected, "{answer}");
        }
    }
}
