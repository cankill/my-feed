//! Посты нового формата Telegram: статья из блоков прямо в сообщении. Превращаем её
//! в обычный текст с разметкой, чтобы дальше она ничем не отличалась от других постов.

use grammers_client::tl::enums::{self, PageBlock as B, RichText as T};
use grammers_client::tl::types;

use crate::source::Entity;

#[derive(Debug, Default)]
pub struct Article {
    pub text: String,
    pub entities: Vec<Entity>,
    /// Номера картинок, видео и файлов в том порядке, в каком они стоят в статье.
    pub media: Vec<i64>,
    /// Длина текста в единицах UTF-16.
    units: i32,
    /// Вложенность списка.
    depth: usize,
    /// Только что поставили начало пункта или цитаты: перенос строки не нужен.
    opened: bool,
}

pub fn article(message: &types::RichMessage) -> Article {
    let mut article = Article::default();
    article.blocks(&message.blocks);
    article
        .entities
        .sort_by_key(|e| (e.offset, std::cmp::Reverse(e.length)));
    article
}

impl Article {
    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        self.units += i32::try_from(text.encode_utf16().count()).unwrap_or(i32::MAX);
        self.opened = false;
    }

    /// Начинает новый абзац. Внутри списка пустых строк не оставляем.
    fn paragraph(&mut self) {
        self.lines(if self.depth > 0 { 1 } else { 2 });
    }

    fn lines(&mut self, count: usize) {
        if self.text.is_empty() || std::mem::take(&mut self.opened) {
            return;
        }
        let have = self.text.len() - self.text.trim_end_matches('\n').len();
        self.push(&"\n".repeat(count.saturating_sub(have)));
    }

    fn marked(&mut self, kind: &'static str, url: Option<&str>, inside: impl FnOnce(&mut Self)) {
        let offset = self.units;
        inside(self);
        if self.units > offset {
            self.entities.push(Entity {
                kind,
                offset,
                length: self.units - offset,
                url: url.map(str::to_owned),
            });
        }
    }

    fn blocks(&mut self, blocks: &[B]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &B) {
        match block {
            B::Title(b) => self.heading(&b.text),
            B::Subtitle(b) => self.heading(&b.text),
            B::Header(b) => self.heading(&b.text),
            B::Subheader(b) => self.heading(&b.text),
            B::Kicker(b) => self.heading(&b.text),
            B::Heading1(b) => self.heading(&b.text),
            B::Heading2(b) => self.heading(&b.text),
            B::Heading3(b) => self.heading(&b.text),
            B::Heading4(b) => self.heading(&b.text),
            B::Heading5(b) => self.heading(&b.text),
            B::Heading6(b) => self.heading(&b.text),
            B::Paragraph(b) => self.plain(&b.text),
            B::Footer(b) => self.plain(&b.text),
            B::Thinking(b) => self.plain(&b.text),
            B::AuthorDate(b) => self.plain(&b.author),
            B::Preformatted(b) => {
                self.paragraph();
                self.marked("pre", None, |a| a.rich(&b.text));
            }
            B::Math(b) => {
                self.paragraph();
                self.marked("code", None, |a| a.push(&b.source));
            }
            B::Blockquote(b) => {
                let kind = if b.collapsed { "long_quote" } else { "quote" };
                self.quote(kind, |a| a.rich(&b.text), &b.caption);
            }
            B::Pullquote(b) => self.quote("quote", |a| a.rich(&b.text), &b.caption),
            B::BlockquoteBlocks(b) => self.quote("quote", |a| a.blocks(&b.blocks), &b.caption),
            B::List(b) => self.list(&b.items),
            B::OrderedList(b) => self.ordered_list(b),
            B::Table(b) => self.table(b),
            B::Details(b) => {
                self.heading(&b.title);
                self.blocks(&b.blocks);
            }
            B::Photo(b) => self.media(b.photo_id, &b.caption),
            B::Video(b) => self.media(b.video_id, &b.caption),
            B::Audio(b) => self.media(b.audio_id, &b.caption),
            B::Document(b) => self.media(b.document_id, &b.caption),
            B::Cover(b) => self.block(&b.cover),
            B::Collage(b) => {
                self.blocks(&b.items);
                self.caption(&b.caption);
            }
            B::Slideshow(b) => {
                self.blocks(&b.items);
                self.caption(&b.caption);
            }
            B::Embed(b) => {
                if let Some(url) = &b.url {
                    self.paragraph();
                    self.link(url, |a| a.push(url));
                }
                self.caption(&b.caption);
            }
            B::EmbedPost(b) => {
                self.paragraph();
                self.link(&b.url, |a| a.push(&b.author));
                self.blocks(&b.blocks);
                self.caption(&b.caption);
            }
            B::RelatedArticles(b) => {
                self.heading(&b.title);
                for enums::PageRelatedArticle::Article(article) in &b.articles {
                    self.lines(1);
                    let title = article.title.as_ref().unwrap_or(&article.url);
                    self.link(&article.url, |a| a.push(title));
                }
            }
            B::Map(b) => self.caption(&b.caption),
            B::ButtonRow(b) => {
                for enums::PageButton::Button(button) in &b.buttons {
                    if let enums::InlineButtonType::Url(link) = &button.r#type {
                        self.lines(1);
                        self.link(&link.url, |a| a.rich(&button.text));
                    }
                }
            }
            B::Divider => self.paragraph(),
            B::Unsupported | B::Anchor(_) | B::Channel(_) | B::InputPageBlockMap(_) => {}
        }
    }

    fn plain(&mut self, text: &T) {
        self.paragraph();
        self.rich(text);
    }

    fn heading(&mut self, text: &T) {
        self.paragraph();
        self.marked("bold", None, |a| a.rich(text));
    }

    fn link(&mut self, url: &str, inside: impl FnOnce(&mut Self)) {
        self.marked("link", Some(url), inside);
    }

    fn quote(&mut self, kind: &'static str, inside: impl FnOnce(&mut Self), caption: &T) {
        self.paragraph();
        self.marked(kind, None, |a| {
            a.opened = true;
            inside(a);
            if !matches!(caption, T::TextEmpty) {
                a.lines(1);
                a.marked("italic", None, |a| a.rich(caption));
            }
        });
    }

    fn media(&mut self, id: i64, caption: &enums::PageCaption) {
        self.media.push(id);
        self.caption(caption);
    }

    fn caption(&mut self, caption: &enums::PageCaption) {
        let enums::PageCaption::Caption(caption) = caption;
        for text in [&caption.text, &caption.credit] {
            if !matches!(text, T::TextEmpty) {
                self.paragraph();
                self.marked("italic", None, |a| a.rich(text));
            }
        }
    }

    fn item(&mut self, marker: &str, checkbox: Option<bool>, inside: impl FnOnce(&mut Self)) {
        self.lines(1);
        self.push(&"    ".repeat(self.depth));
        let marker = match checkbox {
            Some(true) => "☑",
            Some(false) => "☐",
            None => marker,
        };
        self.push(marker);
        self.push(" ");
        self.opened = true;
        self.depth += 1;
        inside(self);
        self.depth -= 1;
        self.opened = false;
    }

    fn list(&mut self, items: &[enums::PageListItem]) {
        self.paragraph();
        for item in items {
            match item {
                enums::PageListItem::Text(i) => {
                    let checkbox = i.checkbox.then_some(i.checked);
                    self.item("•", checkbox, |a| a.rich(&i.text));
                }
                enums::PageListItem::Blocks(i) => {
                    let checkbox = i.checkbox.then_some(i.checked);
                    self.item("•", checkbox, |a| a.blocks(&i.blocks));
                }
            }
        }
    }

    fn ordered_list(&mut self, list: &types::PageBlockOrderedList) {
        self.paragraph();
        let step = if list.reversed { -1 } else { 1 };
        let last = i32::try_from(list.items.len()).unwrap_or(i32::MAX);
        let mut number = list.start.unwrap_or(if list.reversed { last } else { 1 });
        for item in &list.items {
            let (num, value) = match item {
                enums::PageListOrderedItem::Text(i) => (&i.num, i.value),
                enums::PageListOrderedItem::Blocks(i) => (&i.num, i.value),
            };
            number = value.unwrap_or(number);
            let marker = match num {
                Some(num) if num.ends_with(|c: char| c.is_alphanumeric()) => format!("{num}."),
                Some(num) => num.clone(),
                None => format!("{number}."),
            };
            match item {
                enums::PageListOrderedItem::Text(i) => {
                    let checkbox = i.checkbox.then_some(i.checked);
                    self.item(&marker, checkbox, |a| a.rich(&i.text));
                }
                enums::PageListOrderedItem::Blocks(i) => {
                    let checkbox = i.checkbox.then_some(i.checked);
                    self.item(&marker, checkbox, |a| a.blocks(&i.blocks));
                }
            }
            number = number.saturating_add(step);
        }
    }

    /// На телефоне широкая таблица не поместится, поэтому каждая строка — строка текста.
    fn table(&mut self, table: &types::PageBlockTable) {
        self.heading(&table.title);
        self.paragraph();
        for enums::PageTableRow::Row(row) in &table.rows {
            self.lines(1);
            for (n, enums::PageTableCell::Cell(cell)) in row.cells.iter().enumerate() {
                if n > 0 {
                    self.push(" | ");
                }
                match &cell.text {
                    Some(text) if cell.header => self.marked("bold", None, |a| a.rich(text)),
                    Some(text) => self.rich(text),
                    None => {}
                }
            }
        }
    }

    fn rich(&mut self, text: &T) {
        match text {
            T::TextEmpty | T::TextImage(_) => {}
            T::TextPlain(t) => self.push(&t.text),
            T::TextConcat(t) => t.texts.iter().for_each(|t| self.rich(t)),
            T::TextBold(t) => self.marked("bold", None, |a| a.rich(&t.text)),
            T::TextItalic(t) => self.marked("italic", None, |a| a.rich(&t.text)),
            T::TextUnderline(t) => self.marked("underline", None, |a| a.rich(&t.text)),
            T::TextStrike(t) => self.marked("strike", None, |a| a.rich(&t.text)),
            T::TextFixed(t) => self.marked("code", None, |a| a.rich(&t.text)),
            T::TextSpoiler(t) => self.marked("spoiler", None, |a| a.rich(&t.text)),
            T::TextMath(t) => self.marked("code", None, |a| a.push(&t.source)),
            T::TextUrl(t) => self.link(&t.url, |a| a.rich(&t.text)),
            T::TextEmail(t) => {
                self.link(&format!("mailto:{}", t.email), |a| a.rich(&t.text));
            }
            T::TextPhone(t) => self.link(&format!("tel:{}", t.phone), |a| a.rich(&t.text)),
            T::TextAutoUrl(t) => self.marked("url", None, |a| a.rich(&t.text)),
            T::TextAutoEmail(t) => self.marked("email", None, |a| a.rich(&t.text)),
            T::TextAutoPhone(t) => self.marked("phone", None, |a| a.rich(&t.text)),
            T::TextMention(t) => self.marked("mention", None, |a| a.rich(&t.text)),
            T::TextButton(t) => match &t.r#type {
                enums::InlineButtonType::Url(link) => self.link(&link.url, |a| a.rich(&t.text)),
                _ => self.rich(&t.text),
            },
            T::TextCustomEmoji(t) => self.push(&t.alt),
            T::TextSubscript(t) => self.rich(&t.text),
            T::TextSuperscript(t) => self.rich(&t.text),
            T::TextMarked(t) => self.rich(&t.text),
            T::TextAnchor(t) => self.rich(&t.text),
            T::TextHashtag(t) => self.rich(&t.text),
            T::TextBotCommand(t) => self.rich(&t.text),
            T::TextCashtag(t) => self.rich(&t.text),
            T::TextBankCard(t) => self.rich(&t.text),
            T::TextMentionName(t) => self.rich(&t.text),
            T::TextDate(t) => self.rich(&t.text),
            T::TextDiff(t) => self.rich(&t.text),
            T::TextTonAddress(t) => self.rich(&t.text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> T {
        types::TextPlain { text: text.into() }.into()
    }

    fn paragraph(text: T) -> B {
        types::PageBlockParagraph { text }.into()
    }

    fn item(text: &str) -> enums::PageListItem {
        types::PageListItemText {
            checkbox: false,
            checked: false,
            text: plain(text),
        }
        .into()
    }

    fn read(blocks: Vec<B>) -> Article {
        article(&types::RichMessage {
            rtl: false,
            part: false,
            blocks,
            photos: Vec::new(),
            documents: Vec::new(),
        })
    }

    /// Куски текста под разметкой, как их увидит экран.
    fn marks(article: &Article) -> Vec<(&'static str, String)> {
        let units: Vec<u16> = article.text.encode_utf16().collect();
        let cut = |e: &Entity| {
            let from = e.offset as usize;
            String::from_utf16(&units[from..from + e.length as usize]).unwrap()
        };
        article.entities.iter().map(|e| (e.kind, cut(e))).collect()
    }

    #[test]
    fn article_becomes_text_with_markup() {
        let link = types::TextUrl {
            text: types::TextBold {
                text: plain("сайте"),
            }
            .into(),
            url: "https://example.com".into(),
            webpage_id: 0,
        };
        let sentence = types::TextConcat {
            texts: vec![plain("Подробности 🔥 на "), link.into(), plain(".")],
        };
        let inner = types::PageBlockList {
            items: vec![item("вложенный")],
        };
        let nested = types::PageListItemBlocks {
            checkbox: false,
            checked: false,
            blocks: vec![paragraph(plain("второй")), inner.into()],
        };
        let found = read(vec![
            types::PageBlockHeading1 {
                text: plain("Заголовок"),
            }
            .into(),
            paragraph(sentence.into()),
            types::PageBlockList {
                items: vec![item("первый"), nested.into()],
            }
            .into(),
            B::Divider,
            paragraph(plain("Конец")),
        ]);
        assert_eq!(
            found.text,
            "Заголовок\n\nПодробности 🔥 на сайте.\n\n• первый\n• второй\n    • вложенный\n\nКонец"
        );
        let mut marks = marks(&found);
        marks.sort();
        assert_eq!(
            marks,
            [
                ("bold", "Заголовок".to_owned()),
                ("bold", "сайте".to_owned()),
                ("link", "сайте".to_owned()),
            ]
        );
    }

    #[test]
    fn quotes_tables_and_pictures_are_kept() {
        let cell = |text: &str, header| {
            enums::PageTableCell::Cell(types::PageTableCell {
                header,
                align_center: false,
                align_right: false,
                valign_middle: false,
                valign_bottom: false,
                text: Some(plain(text)),
                colspan: None,
                rowspan: None,
            })
        };
        let row = |cells| enums::PageTableRow::Row(types::PageTableRow { cells });
        let found = read(vec![
            types::PageBlockPhoto {
                spoiler: false,
                photo_id: 5,
                caption: types::PageCaption {
                    text: plain("Подпись"),
                    credit: T::TextEmpty,
                }
                .into(),
                url: None,
                webpage_id: None,
            }
            .into(),
            types::PageBlockBlockquoteBlocks {
                blocks: vec![paragraph(plain("Раз")), paragraph(plain("Два"))],
                caption: T::TextEmpty,
            }
            .into(),
            types::PageBlockTable {
                bordered: false,
                striped: false,
                compact: false,
                title: T::TextEmpty,
                rows: vec![
                    row(vec![cell("Модель", true), cell("Память", true)]),
                    row(vec![cell("Gemma", false), cell("8 ГБ", false)]),
                ],
            }
            .into(),
        ]);
        assert_eq!(found.media, [5]);
        assert_eq!(
            found.text,
            "Подпись\n\nРаз\n\nДва\n\nМодель | Память\nGemma | 8 ГБ"
        );
        let marks = marks(&found);
        assert_eq!(marks[0], ("italic", "Подпись".to_owned()));
        assert_eq!(marks[1], ("quote", "Раз\n\nДва".to_owned()));
        assert_eq!(marks[2], ("bold", "Модель".to_owned()));
    }
}
