#[cfg(feature = "tui")]
pub(crate) fn wide(text: &str) -> usize {
    match text.is_ascii() {
        true => text.len(),
        false => ratatui::text::Span::raw(text).width(),
    }
}

#[cfg(not(feature = "tui"))]
pub(crate) fn wide(text: &str) -> usize {
    text.chars().map(cells).sum()
}

#[cfg(not(feature = "tui"))]
fn cells(letter: char) -> usize {
    match u32::from(letter) {
        0..0x20 | 0x7F..0xA0 | 0x300..=0x36F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

pub fn begins(text: &str, word: &str) -> bool {
    let inside = |at: usize| text[..at].ends_with(char::is_alphanumeric);
    text.match_indices(word).any(|(at, _)| !inside(at))
}

pub(crate) fn pad(text: &str, room: usize) -> String {
    format!("{text}{}", " ".repeat(room.saturating_sub(wide(text))))
}

fn fitting(text: &str, room: usize) -> usize {
    let mut used = 0;
    let past = text.char_indices().find(|(_, letter)| {
        used += wide(letter.encode_utf8(&mut [0; 4]));
        used > room
    });
    past.map_or(text.len(), |(at, _)| at)
}

pub(crate) fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let words = raw.trim_start_matches(' ');
        let indent = raw.len() - words.len();
        let indent = if indent < width { indent } else { 0 };
        let start = " ".repeat(indent);
        let room = width.max(1) - indent;
        let mut line = String::new();
        for word in words.split(' ') {
            let used = wide(&line);
            if used > 0 && used + 1 + wide(word) > room {
                lines.push(format!("{start}{}", std::mem::take(&mut line)));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            while wide(&line) > room {
                let first = line.chars().next().map_or(1, char::len_utf8);
                let rest = line.split_off(fitting(&line, room).max(first));
                lines.push(format!("{start}{}", std::mem::replace(&mut line, rest)));
            }
        }
        lines.push(format!("{start}{line}").trim_end().to_string());
    }
    lines
}

#[cfg(feature = "tui")]
pub(crate) fn cut(text: &str, room: usize) -> String {
    if wide(text) <= room {
        return text.to_string();
    }
    let room = room.saturating_sub(1);
    let (kept, rest) = text.split_at(fitting(text, room));
    let whole = rest.starts_with(' ');
    let end = kept
        .rfind(' ')
        .filter(|at| !whole && wide(&kept[..*at]) * 3 >= room * 2)
        .unwrap_or(kept.len());
    format!("{}…", kept[..end].trim_end())
}
