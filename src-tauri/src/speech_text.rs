//! Текст для озвучивания: чистка Markdown и нарезка потока ответа на фразы,
//! чтобы синтез начинался до окончания ответа модели.

/// Минимальная длина фразы для разреза по точке: защищает от обрывков.
const MIN_SENTENCE_CHARS: usize = 14;
/// Короткие фразы придерживаются и склеиваются со следующей: иначе приветствие
/// и вопрос уходят в Fish Audio разными запросами и звучат разными голосами.
const MIN_PHRASE_CHARS: usize = 40;
/// Более длинную фразу без явного конца режем по последнему разделителю.
const MAX_SEGMENT_CHARS: usize = 320;

/// Аббревиатуры, после которых точка не заканчивает фразу.
const ABBREVIATIONS: &[&str] = &[
    "г", "д", "е", "т", "пр", "др", "тыс", "млн", "млрд", "руб", "ул", "пл", "кв", "км", "кг",
    "см", "мм", "мин", "сек", "ч", "стр", "гл", "рис", "табл", "напр", "им", "ms", "mr", "mrs",
    "dr", "vs", "etc", "e.g", "i.e", "fig", "no", "коп", "обл", "пос", "им",
];

/// Нарезает поток Markdown на фразы. Блоки кода не произносятся и не разрываются.
#[derive(Default)]
pub struct SentenceSplitter {
    buffer: String,
    /// Короткая фраза, ждущая продолжения.
    pending: String,
}

impl SentenceSplitter {
    pub fn new() -> Self {
        SentenceSplitter::default()
    }

    /// Подаёт очередной фрагмент ответа и возвращает готовые фразы без разметки.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buffer.push_str(delta);
        self.take(false)
    }

    /// Отдаёт всё, что осталось в буфере.
    pub fn finish(&mut self) -> Vec<String> {
        self.take(true)
    }

    fn take(&mut self, final_flush: bool) -> Vec<String> {
        let mut phrases = Vec::new();
        loop {
            let text = std::mem::take(&mut self.buffer);
            match split_once(&text, final_flush) {
                Some((phrase, rest)) => {
                    self.buffer = rest;
                    if !phrase.is_empty() {
                        append_phrase(&mut self.pending, &phrase);
                        if final_flush || speech_len(&self.pending) >= MIN_PHRASE_CHARS {
                            phrases.push(std::mem::take(&mut self.pending));
                        }
                    }
                }
                None => {
                    self.buffer = text;
                    break;
                }
            }
        }
        if final_flush && !self.pending.is_empty() {
            phrases.push(std::mem::take(&mut self.pending));
        }
        phrases
    }
}

fn speech_len(text: &str) -> usize {
    text.chars().filter(|ch| ch.is_alphanumeric()).count()
}

/// Склеивает короткие фразы, не давая им слипнуться без знака конца.
fn append_phrase(pending: &mut String, phrase: &str) {
    if pending.is_empty() {
        pending.push_str(phrase);
        return;
    }
    pending.push_str(
        if pending
            .chars()
            .last()
            .is_some_and(|ch| !ch.is_alphanumeric())
        {
            " "
        } else {
            ". "
        },
    );
    pending.push_str(phrase);
}

/// Отрезает от `text` первую готовую фразу. Возвращает её (уже без разметки)
/// и остаток; `None`, если границы ещё нет и резать нельзя.
///
/// Буфер всегда начинается вне блока кода: внутри блока ничего не режется,
/// поэтому состояние ограды достаточно держать локально.
fn split_once(text: &str, final_flush: bool) -> Option<(String, String)> {
    if text.is_empty() {
        return None;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut in_code = false;
    let mut in_fence = false;
    let mut in_heading = false;
    let mut index = 0;
    let mut cut = None;
    while index < chars.len() {
        let (position, current) = chars[index];
        let at_line_start = position == 0 || chars[index - 1].1 == '\n';
        if at_line_start {
            in_heading = current == '#';
            if let Some(marker) = ["```", "~~~"]
                .into_iter()
                .find(|marker| text[position..].starts_with(marker))
            {
                if in_fence {
                    // Закрывающая ограда: весь блок кода уходит молча.
                    in_fence = false;
                    cut = Some(line_end(&chars, position + marker.len()));
                    break;
                }
                in_fence = true;
                index += marker.len();
                continue;
            }
        }
        if in_fence {
            index += 1;
            continue;
        }
        match current {
            '`' => in_code = !in_code,
            '\n' if !in_code => {
                // Конец заголовка, пустая строка или начало нового блока списка и таблицы.
                let next = chars.get(index + 1).map(|(_, ch)| *ch);
                let starts_block = match next {
                    Some('\n' | '#' | '|' | '>') => true,
                    Some('-' | '*' | '+') => chars.get(index + 2).is_some_and(|(_, ch)| *ch == ' '),
                    Some(ch) if ch.is_ascii_digit() => chars
                        .get(index + 2)
                        .is_some_and(|(_, ch)| *ch == '.' || *ch == ')'),
                    _ => false,
                };
                if (starts_block || in_heading) && position > 0 {
                    cut = Some(position + 1);
                    break;
                }
            }
            '.' | '!' | '?' | '…' | '。' | '！' | '？' if !in_code => {
                if let Some(end) = sentence_cut(&chars, index, final_flush) {
                    let speech = to_speech(&text[..end]);
                    let long_enough = speech.chars().filter(|ch| ch.is_alphanumeric()).count()
                        >= MIN_SENTENCE_CHARS;
                    if final_flush || long_enough {
                        return Some((speech, text[end..].to_string()));
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    let Some(cut) = cut else {
        // Внутри блока кода не режем никогда: ждём закрывающую ограду.
        if in_fence || text.chars().count() <= MAX_SEGMENT_CHARS {
            return final_flush
                .then(|| (to_speech(text), String::new()))
                .filter(|(speech, _)| !speech.is_empty());
        }
        // Слишком длинную фразу без явного конца режем по последнему разделителю.
        let limit = chars[MAX_SEGMENT_CHARS].0;
        let end = text[..limit]
            .rfind([' ', ',', ';', '\n'])
            .map(|separator| separator + 1)?;
        return Some((to_speech(&text[..end]), text[end..].to_string()));
    };
    Some((to_speech(&text[..cut]), text[cut..].to_string()))
}

fn line_end(chars: &[(usize, char)], from: usize) -> usize {
    chars
        .iter()
        .skip_while(|(position, _)| *position < from)
        .find(|(_, ch)| *ch == '\n')
        .map(|(position, _)| position + 1)
        .unwrap_or_else(|| {
            chars
                .last()
                .map(|(position, ch)| position + ch.len_utf8())
                .unwrap_or(0)
        })
}

/// Где заканчивается фраза: знак, закрывающие кавычки, затем пробел или конец текста.
fn sentence_cut(chars: &[(usize, char)], index: usize, final_flush: bool) -> Option<usize> {
    let (position, current) = chars[index];
    let mut next = index + 1;
    while matches!(
        chars.get(next).map(|(_, ch)| *ch),
        Some('"' | '«' | '»' | '“' | '”' | '’' | ')' | ']' | '\'')
    ) {
        next += 1;
    }
    match chars.get(next) {
        None if final_flush => {}
        None => return None,
        Some((_, ch)) if ch.is_whitespace() => {}
        Some(_) => return None,
    }
    // Десятичные дроби и номера точкой не заканчиваются.
    if chars
        .get(index.wrapping_sub(1))
        .is_some_and(|(_, ch)| ch.is_ascii_digit())
    {
        return None;
    }
    // Инициалы и аббревиатуры внутри предложения.
    if chars
        .get(index.wrapping_sub(1))
        .is_some_and(|(_, ch)| ch.is_alphabetic())
    {
        let word: String = chars[..index]
            .iter()
            .rev()
            .take_while(|(_, ch)| ch.is_alphabetic())
            .map(|(_, ch)| *ch)
            .collect();
        let at_sentence_start = chars[..index]
            .iter()
            .rev()
            .find(|(_, ch)| !ch.is_alphabetic())
            .is_none_or(|(_, ch)| *ch == '\n');
        let length = word.chars().count();
        if length <= 1
            || (length <= 4
                && !at_sentence_start
                && ABBREVIATIONS.contains(&word.to_lowercase().as_str()))
        {
            return None;
        }
    }
    Some(
        position
            + current.len_utf8()
            + chars[index + 1..next]
                .iter()
                .map(|(_, ch)| ch.len_utf8())
                .sum::<usize>(),
    )
}

/// Убирает разметку и оставляет только то, что нужно произнести.
pub fn to_speech(markdown: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut line = raw_line.trim();
        if line.starts_with('|') {
            if line.chars().all(|ch| matches!(ch, '|' | '-' | ':' | ' ')) {
                continue;
            }
            let cells: Vec<String> = line
                .trim_matches('|')
                .split('|')
                .map(|cell| inline(cell.trim()))
                .filter(|cell| !cell.is_empty())
                .collect();
            append_sentence(&mut out, &cells.join(", "));
            continue;
        }
        while let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
        }
        append_sentence(
            &mut out,
            &inline(strip_list_marker(line.trim_start_matches('#').trim())),
        );
    }
    decode_entities(&collapse_spaces(out.trim()))
}

/// Склеивает строки в один текст: законченные фразы разделяет пробелом,
/// незаконченные (заголовки, пункты списка) — точкой.
fn append_sentence(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str(if out.ends_with(['.', '!', '?', '…', ':', ';']) {
            " "
        } else {
            ". "
        });
    }
    out.push_str(text);
}

fn strip_list_marker(line: &str) -> &str {
    let after_bullet = ["- ", "* ", "+ ", "• "]
        .into_iter()
        .find_map(|marker| line.strip_prefix(marker));
    let line = after_bullet.unwrap_or(line);
    let line = ["[ ] ", "[x] ", "[X] "]
        .into_iter()
        .find_map(|marker| line.strip_prefix(marker))
        .unwrap_or(line);
    let digits = line.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if (1..=3).contains(&digits) {
        let after = &line[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            return rest;
        }
    }
    line
}

/// Строчные элементы: ссылки, картинки, код, выделение, HTML, эмодзи.
fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current == '[' || (current == '!' && chars.get(index + 1) == Some(&'[')) {
            let open = usize::from(current == '!');
            if let Some((label, next)) = bracket_link(&chars, index + open) {
                out.push_str(&label);
                index += open + next;
                continue;
            }
        }
        match current {
            '`' => {
                let run = chars[index..].iter().take_while(|ch| **ch == '`').count();
                let start = index + run;
                let closing = (start..=chars.len() - run)
                    .find(|position| chars[*position..].starts_with(&chars[index..start]));
                match closing.filter(|position| *position > start) {
                    Some(position) => {
                        out.push_str(&plain(&chars[start..position]));
                        index = position + run;
                    }
                    _ => index = start,
                }
            }
            '\\' if chars.get(index + 1).is_some_and(char::is_ascii_punctuation) => {
                out.push(chars[index + 1]);
                index += 2;
            }
            // HTML-тег: от `<` до `>`, внутри только буквы, цифры и атрибуты.
            '<' if chars
                .get(index + 1)
                .is_some_and(|ch| ch.is_ascii_alphabetic() || *ch == '/') =>
            {
                match (index + 1..chars.len())
                    .find(|position| chars[*position] == '>' || chars[*position] == '<')
                {
                    Some(end) if chars[end] == '>' => index = end + 1,
                    _ => index += 1,
                }
            }
            '*' | '_' | '~' | '#' => index += 1,
            _ => {
                if is_speech_char(current) {
                    out.push(current);
                }
                index += 1;
            }
        }
    }
    collapse_spaces(out.trim())
}

/// `[текст](адрес)` и `![подпись](адрес)` → текст. Без адреса скобка остаётся.
fn bracket_link(chars: &[char], open: usize) -> Option<(String, usize)> {
    let mut depth = 0_usize;
    let mut cursor = open;
    while cursor < chars.len() {
        match chars[cursor] {
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    if chars.get(cursor + 1) != Some(&'(') {
                        return None;
                    }
                    let close =
                        (cursor + 2..chars.len()).find(|position| chars[*position] == ')')?;
                    return Some((plain(&chars[open + 1..cursor]), close + 1 - open));
                }
            }
            _ => {}
        }
        cursor += 1;
    }
    None
}

fn plain(chars: &[char]) -> String {
    chars
        .iter()
        .copied()
        .filter(|ch| is_speech_char(*ch) && !matches!(ch, '*' | '_' | '~' | '#'))
        .collect()
}

fn is_speech_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || ch.is_whitespace()
        || ch.is_ascii_punctuation()
        || matches!(
            ch,
            '«' | '»'
                | '„'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '–'
                | '—'
                | '…'
                | '№'
                | '−'
                | '₽'
                | '€'
                | '£'
                | '¥'
                | '§'
                | '•'
        )
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        }
    }
    out
}

fn decode_entities(text: &str) -> String {
    const ENTITIES: &[(&str, &str)] = &[
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&mdash;", "—"),
        ("&ndash;", "–"),
        ("&laquo;", "«"),
        ("&raquo;", "»"),
    ];
    ENTITIES
        .iter()
        .fold(text.to_string(), |text, (entity, replacement)| {
            text.replace(entity, replacement)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_common_markdown() {
        assert_eq!(
            to_speech("**Жирный** и *курсив*, `код()`"),
            "Жирный и курсив, код()"
        );
        assert_eq!(
            to_speech("## Заголовок\n- первый пункт\n- второй"),
            "Заголовок. первый пункт. второй"
        );
        assert_eq!(
            to_speech("Смотри [документацию](https://example.com) и ![схему](a.png)."),
            "Смотри документацию и схему."
        );
        assert_eq!(
            to_speech("```rust\nfn main() {}\n```\nПосле кода."),
            "После кода."
        );
        assert_eq!(
            to_speech("| Имя | Возраст |\n|---|---|\n| Анна | 30 |"),
            "Имя, Возраст. Анна, 30"
        );
        assert_eq!(
            to_speech("> Цитата\n1. Шаг один\n2. Шаг два"),
            "Цитата. Шаг один. Шаг два"
        );
        assert_eq!(
            to_speech("Отлично! 😀 <b>Жирный текст</b> &amp; ещё"),
            "Отлично! Жирный текст & ещё"
        );
        assert_eq!(to_speech("- [x] сделано\n2) второй"), "сделано. второй");
        assert_eq!(to_speech("Цена [1] и `x`"), "Цена [1] и x");
    }

    #[test]
    fn splits_stream_by_sentences() {
        let mut splitter = SentenceSplitter::new();
        assert!(splitter
            .push("Сегодня в Москве солнечно, темпера")
            .is_empty());
        assert_eq!(
            splitter.push("тура +21 градус. Завтра ожидаются осадки."),
            vec!["Сегодня в Москве солнечно, температура +21 градус."]
        );
        assert_eq!(splitter.finish(), vec!["Завтра ожидаются осадки."]);
        assert_eq!(splitter.finish(), Vec::<String>::new());
    }

    #[test]
    fn keeps_abbreviations_and_decimals_together() {
        let mut splitter = SentenceSplitter::new();
        let phrases = splitter
            .push("Это А. С. Пушкин, написано в г. Москве, число 3.14 точное. Конец фразы.");
        assert_eq!(
            phrases,
            vec!["Это А. С. Пушкин, написано в г. Москве, число 3.14 точное."]
        );
        assert_eq!(splitter.finish(), vec!["Конец фразы."]);
    }

    #[test]
    fn closing_quote_stays_with_sentence() {
        let mut splitter = SentenceSplitter::new();
        assert!(splitter
            .push("Он сказал: «Мы придём завтра вечером.» И ушёл.")
            .is_empty());
        assert_eq!(
            splitter.finish(),
            vec!["Он сказал: «Мы придём завтра вечером.» И ушёл."]
        );
    }

    #[test]
    fn short_greeting_is_synthesized_with_the_question() {
        let mut splitter = SentenceSplitter::new();
        assert!(splitter.push("Привет, сука!\n\n").is_empty());
        assert!(splitter.push("Чем могу помочь?").is_empty());
        assert_eq!(splitter.finish(), vec!["Привет, сука! Чем могу помочь?"]);
    }

    #[test]
    fn code_block_is_never_split_or_spoken() {
        let mut splitter = SentenceSplitter::new();
        assert!(splitter
            .push("Сначала текст объяснения. Потом код:\n```py\nif x > 1:\n    print('го")
            .is_empty());
        assert!(splitter
            .push("тово.')\n```\nА вот продолжение мысли здесь.")
            .is_empty());
        assert_eq!(
            splitter.finish(),
            vec!["Сначала текст объяснения. Потом код: А вот продолжение мысли здесь."]
        );
    }

    #[test]
    fn long_unpunctuated_text_is_cut_at_separator() {
        let mut splitter = SentenceSplitter::new();
        let phrases = splitter.push(&"слово ".repeat(80));
        assert_eq!(phrases.len(), 1);
        assert!(
            phrases[0].chars().count() < 330,
            "{}",
            phrases[0].chars().count()
        );
        assert!(phrases[0].ends_with("слово"));
        assert!(!splitter.finish().is_empty());
    }

    #[test]
    fn headings_and_lists_merge_into_short_phrases() {
        let mut splitter = SentenceSplitter::new();
        let phrases = splitter.push(
            "Вступление\n# Заголовок раздела\nТекст раздела, который достаточно длинный. Ещё",
        );
        assert_eq!(
            phrases,
            vec!["Вступление. Заголовок раздела. Текст раздела, который достаточно длинный."]
        );
        assert_eq!(splitter.finish(), vec!["Ещё"]);
    }

    #[test]
    fn sentence_ending_at_stream_end_is_delivered_on_finish() {
        let mut splitter = SentenceSplitter::new();
        assert!(splitter.push("Короткий ответ без точки").is_empty());
        assert_eq!(splitter.finish(), vec!["Короткий ответ без точки"]);
    }
}
