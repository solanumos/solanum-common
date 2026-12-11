use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{awk, config, fs, log};

const DEFAULT: &str = include_str!("default-theme.toml");
const MOST: u64 = 1 << 20;
const TOKENS: [&str; 6] = ["bg", "fg", "fg-2", "raise", "line", "dim"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub file: Option<PathBuf>,
    pub line: usize,
    pub text: String,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), 0) => write!(out, "{}: {}", file.display(), self.text),
            (Some(file), line) => write!(out, "{}:{line}: {}", file.display(), self.text),
            (None, 0) => write!(out, "{}", self.text),
            (None, line) => write!(out, "line {line}: {}", self.text),
        }
    }
}

impl std::error::Error for Error {}

fn failed(line: usize, text: String) -> Error {
    Error {
        file: None,
        line,
        text,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl fmt::Display for Colour {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl Colour {
    pub const BLACK: Colour = Colour { r: 0, g: 0, b: 0 };
    pub const WHITE: Colour = Colour {
        r: 255,
        g: 255,
        b: 255,
    };

    pub fn parse(text: &str) -> Option<Colour> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let pair = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
        Some(Colour {
            r: pair(0)?,
            g: pair(2)?,
            b: pair(4)?,
        })
    }
}

fn colour_text(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn size_text(value: &str) -> bool {
    let (whole, part) = value.split_once('.').unwrap_or((value, "1"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits(whole) && digits(part)
}

fn token(key: &str) -> bool {
    if TOKENS.contains(&key) {
        return true;
    }
    let Some(number) = key.strip_prefix("color") else {
        return false;
    };
    match number.as_bytes() {
        [digit] => digit.is_ascii_digit(),
        [b'1', digit] => (b'0'..=b'5').contains(digit),
        _ => false,
    }
}

fn plain(text: &str) -> String {
    if let Some(rest) = text.strip_prefix('\'') {
        return rest
            .find('\'')
            .map(|end| &rest[..end])
            .unwrap_or("")
            .to_string();
    }
    if let Some(rest) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut characters = rest.chars();
        while let Some(character) = characters.next() {
            match character {
                '"' => break,
                '\\' => out.extend(characters.next()),
                other => out.push(other),
            }
        }
        return out;
    }
    match text.find('#') {
        Some(at) => text[..at].trim_end_matches([' ', '\t']).to_string(),
        None => text.to_string(),
    }
}

fn records(text: &str) -> Vec<&str> {
    let mut records: Vec<&str> = text.split('\n').collect();
    if text.is_empty() || text.ends_with('\n') {
        records.pop();
    }
    records
}

fn put(list: &mut Vec<(String, String)>, key: &str, value: String) {
    match list.iter_mut().find(|(each, _)| each == key) {
        Some(pair) => pair.1 = value,
        None => list.push((key.to_string(), value)),
    }
}

fn byte(pair: &str) -> u8 {
    u8::from_str_radix(pair, 16).unwrap_or(0)
}

fn slot_at(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(found) = text[start..].find("{{ ") {
        let at = start + found;
        let name = bytes[at + 3..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            .count();
        let end = at + 3 + name;
        if name > 0 && bytes[end..].starts_with(b" }}") {
            return Some((at, end + 3));
        }
        start = at + 1;
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    source: Option<PathBuf>,
    values: Vec<(String, String)>,
    aliases: Vec<(String, String)>,
    resolved: HashMap<String, String>,
    missing: Option<String>,
}

fn standard() -> &'static Theme {
    static STANDARD: OnceLock<Theme> = OnceLock::new();
    STANDARD.get_or_init(|| Theme::parse(DEFAULT).unwrap_or_else(|_| Theme::empty()))
}

impl Default for Theme {
    fn default() -> Theme {
        standard().clone()
    }
}

impl Theme {
    fn empty() -> Theme {
        Theme {
            source: None,
            values: Vec::new(),
            aliases: Vec::new(),
            resolved: HashMap::new(),
            missing: None,
        }
    }

    pub fn parse(text: &str) -> Result<Theme, Error> {
        let mut theme = Theme::empty();
        let mut table = String::new();
        for (index, record) in records(text).into_iter().enumerate() {
            let line = record.trim_start_matches([' ', '\t']);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                table = line.replace(['[', ']', ' ', '\t'], "");
                continue;
            }
            let key = line
                .split('=')
                .next()
                .unwrap_or("")
                .replace([' ', '\t'], "");
            let value = line.split_once('=').map_or(line, |(_, value)| value);
            let value = plain(value.trim_start_matches([' ', '\t']));
            if table == "aliases" {
                put(&mut theme.aliases, &key, value);
            } else if table.is_empty() {
                if token(&key) && !colour_text(&value) {
                    let text = format!("{key} is {value}, which isn't a colour like #RRGGBB");
                    return Err(failed(index + 1, text));
                }
                put(&mut theme.values, &key, value);
            }
        }
        theme.resolve();
        Ok(theme)
    }

    pub fn load(path: &Path) -> Result<Theme, Error> {
        let named = |mut error: Error| {
            error.file = Some(path.to_path_buf());
            error
        };
        let text =
            fs::read_text(path, MOST).map_err(|error| named(failed(0, error.to_string())))?;
        let mut theme = Theme::parse(&text).map_err(named)?;
        theme.source = Some(path.to_path_buf());
        Ok(theme)
    }

    pub fn current() -> Theme {
        let Some(path) = config::find("common", "theme.toml") else {
            log::warn("there's no theme.toml for common, so the default theme is used");
            return Theme::default();
        };
        Theme::load(&path).unwrap_or_else(|error| {
            log::warn(format_args!("{error}; the default theme is used"));
            Theme::default()
        })
    }

    fn resolve(&mut self) {
        let mut resolved: HashMap<String, String> = self.values.iter().cloned().collect();
        loop {
            let mut moved = false;
            for (key, target) in &self.aliases {
                if !resolved.contains_key(key) {
                    if let Some(value) = resolved.get(target).cloned() {
                        resolved.insert(key.clone(), value);
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        let keys: Vec<&str> = self.aliases.iter().map(|(key, _)| key.as_str()).collect();
        self.missing = awk::order(&keys)
            .into_iter()
            .find(|key| !resolved.contains_key(key));
        self.resolved = resolved;
    }

    fn named(&self) -> String {
        self.source.as_ref().map_or_else(
            || String::from("the theme"),
            |path| path.display().to_string(),
        )
    }

    fn slot(&self, name: &str) -> Result<String, String> {
        if let Some(value) = self.resolved.get(name) {
            if value.starts_with('#') && !colour_text(value) {
                return Err(format!(
                    "{name} is {value}, which isn't a colour like #RRGGBB"
                ));
            }
            return Ok(value.clone());
        }
        let (base, kind) = name.rsplit_once('_').unwrap_or(("", name));
        let value = match self.resolved.get(base) {
            Some(value)
                if name.contains('_') && matches!(kind, "strip" | "rgb" | "ansi" | "pt") =>
            {
                value
            }
            _ => return Err(format!("{} has no {name}", self.named())),
        };
        if kind == "pt" {
            if !size_text(value) {
                return Err(format!("{base} isn't a size, so it has no {name}"));
            }
            return Ok(awk::text(awk::value(value) * 3.0 / 4.0));
        }
        if !colour_text(value) {
            return Err(format!("{base} isn't a colour, so it has no {name}"));
        }
        let digits = value[1..].to_ascii_lowercase();
        let rgb = format!(
            "{},{},{}",
            byte(&digits[0..2]),
            byte(&digits[2..4]),
            byte(&digits[4..6])
        );
        Ok(match kind {
            "strip" => value[1..].to_string(),
            "rgb" => rgb,
            _ => format!("38;2;{}", rgb.replace(',', ";")),
        })
    }

    pub fn fill(&self, template: &str) -> Result<String, Error> {
        let lines = records(template);
        if lines.is_empty() {
            return Ok(String::new());
        }
        if let Some(key) = &self.missing {
            let target = self
                .aliases
                .iter()
                .find(|(each, _)| each == key)
                .map_or("", |(_, target)| target.as_str());
            return Err(Error {
                file: self.source.clone(),
                line: 0,
                text: format!("{key} stands for {target}, which it has no value for"),
            });
        }
        let mut out = String::with_capacity(template.len());
        for (index, line) in lines.into_iter().enumerate() {
            let mut rest = line;
            while let Some((start, end)) = slot_at(rest) {
                out.push_str(&rest[..start]);
                let value = self
                    .slot(&rest[start + 3..end - 3])
                    .map_err(|text| failed(index + 1, text))?;
                out.push_str(&value);
                rest = &rest[end..];
            }
            out.push_str(rest);
            out.push('\n');
        }
        Ok(out)
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.resolved.get(key).map(String::as_str)
    }

    pub fn colour(&self, key: &str) -> Colour {
        self.value(key)
            .and_then(Colour::parse)
            .or_else(|| standard().value(key).and_then(Colour::parse))
            .or_else(|| self.value("fg").and_then(Colour::parse))
            .unwrap_or(Colour::WHITE)
    }

    pub fn size(&self, key: &str) -> Option<f64> {
        self.value(key)
            .filter(|value| size_text(value))
            .map(awk::value)
    }

    pub fn keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.values.iter().map(|(key, _)| key.as_str()).collect();
        for (key, _) in &self.aliases {
            if !keys.contains(&key.as_str()) {
                keys.push(key);
            }
        }
        keys
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), Error> {
        let bad_key = key.is_empty()
            || key.starts_with(['#', '['])
            || key.contains(['=', ' ', '\t', '\n', '\r']);
        if bad_key || value.contains(['\n', '\r']) {
            return Err(failed(
                0,
                format!("{key} = {value} can't be a line of theme.toml"),
            ));
        }
        if token(key) && !colour_text(value) {
            return Err(failed(
                0,
                format!("{key} is {value}, which isn't a colour like #RRGGBB"),
            ));
        }
        put(&mut self.values, key, value.to_string());
        self.resolve();
        Ok(())
    }
}

fn quoted(value: &str) -> String {
    if size_text(value) {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

impl fmt::Display for Theme {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (key, value) in &self.values {
            writeln!(out, "{key} = {}", quoted(value))?;
        }
        if !self.aliases.is_empty() {
            writeln!(out, "\n[aliases]")?;
            for (key, target) in &self.aliases {
                writeln!(out, "{key} = {}", quoted(target))?;
            }
        }
        Ok(())
    }
}
