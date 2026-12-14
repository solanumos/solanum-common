use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt::Display;
use std::path::Path;
use std::sync::OnceLock;

use crate::{fs, log, paths};

const MOST: u64 = 1 << 20;

static PACKAGE: OnceLock<String> = OnceLock::new();

pub fn start(package: &str) {
    if PACKAGE.set(package.to_string()).is_err() {
        log::warn(format_args!(
            "words::start({package:?}) is left out: it comes once, before the first t"
        ));
    }
}

fn bare(value: &str) -> &str {
    let value = value.split(':').next().unwrap_or("");
    let value = value.split('.').next().unwrap_or("");
    value.split('@').next().unwrap_or("")
}

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn wanted() -> Vec<String> {
    let own = bare(&setting("SOLANUM_LANGUAGE")).to_string();
    if !own.is_empty() {
        return vec![own];
    }
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .map(setting)
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let locale = bare(&locale).to_string();
    if locale.is_empty() || locale == "C" || locale == "POSIX" {
        return Vec::new();
    }
    let mut wanted: Vec<String> = setting("LANGUAGE")
        .split(':')
        .map(|entry| bare(entry).to_string())
        .collect();
    wanted.push(locale);
    wanted
}

fn languages() -> Vec<String> {
    let wanted = wanted();
    let mut names = Vec::new();
    for language in wanted {
        if language == "C" || language == "POSIX" {
            break;
        }
        let short = language.split('_').next().unwrap_or("").to_string();
        let english = short == "en";
        for name in [language, short] {
            let plain =
                !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..";
            if plain && !names.contains(&name) {
                names.push(name);
            }
        }
        if english {
            break;
        }
    }
    names
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        let verb = rest.get(at..at + 2);
        if let Some(verb @ ("%s" | "%d")) = verb {
            found.push(verb);
        }
        rest = &rest[at + verb.map_or(1, str::len)..];
    }
    found
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match characters.clone().next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            _ => {
                out.push('\\');
                continue;
            }
        }
        characters.next();
    }
    out
}

fn read(path: &Path, table: &mut HashMap<String, String>) {
    let data = match fs::read(path, MOST) {
        Ok(data) => data,
        Err(error) => {
            log::warn(format_args!("{} is left out: {error}", path.display()));
            return;
        }
    };
    for (index, line) in data.split(|&byte| byte == b'\n').enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        let place = format!("{}:{}", path.display(), index + 1);
        let Ok(line) = std::str::from_utf8(line) else {
            log::warn(format_args!(
                "{place}: the line is left out: it isn't UTF-8"
            ));
            continue;
        };
        let Some((english, translated)) = line.split_once('\t') else {
            log::warn(format_args!("{place}: the line is left out: it has no tab"));
            continue;
        };
        let (english, translated) = (unescape(english), unescape(translated));
        if english.is_empty() || translated.trim().is_empty() {
            log::warn(format_args!(
                "{place}: the line is left out: a side is empty"
            ));
            continue;
        }
        if placeholders(&english) != placeholders(&translated) {
            log::warn(format_args!(
                "{place}: the line is left out: its %s and %d aren't the English ones"
            ));
            continue;
        }
        table.entry(english).or_insert(translated);
    }
}

fn catalogue() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let first = PACKAGE.get_or_init(String::new);
        let mut table = HashMap::new();
        let names = languages();
        if names.is_empty() {
            return table;
        }
        let mut packages: Vec<_> = std::fs::read_dir(paths::SHARE)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("words"))
            .collect();
        packages.sort();
        let mut order = Vec::new();
        if let Some(at) = packages
            .iter()
            .position(|words| words.parent().and_then(Path::file_name) == Some(OsStr::new(first)))
        {
            let own = packages.remove(at);
            order.extend(names.iter().map(|name| (own.clone(), name)));
        }
        for name in &names {
            order.extend(packages.iter().map(|words| (words.clone(), name)));
        }
        for (words, name) in order {
            let path = words.join(format!("{name}.tsv"));
            if path.is_file() {
                read(&path, &mut table);
            }
        }
        table
    })
}

pub fn t(english: &str, values: &[&dyn Display]) -> String {
    let text = catalogue().get(english).map_or(english, String::as_str);
    let mut out = String::with_capacity(text.len());
    let mut values = values.iter();
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        let verb = rest.get(at..at + 2);
        out.push_str(&rest[..at]);
        match verb {
            Some("%s" | "%d") => {
                match values.next() {
                    Some(value) => out.push_str(&value.to_string()),
                    None => out.push_str(&rest[at..at + 2]),
                }
                rest = &rest[at + 2..];
            }
            Some("%%") => {
                out.push('%');
                rest = &rest[at + 2..];
            }
            _ => {
                out.push('%');
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}
