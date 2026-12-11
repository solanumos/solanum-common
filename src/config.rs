use std::io;
use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};

use crate::{fs, log, paths};

const MOST: u64 = 1 << 20;

pub(crate) fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

pub(crate) fn inside(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('\0')
        && Path::new(file)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

pub fn folders(name: &str) -> [PathBuf; 4] {
    [
        paths::yours(name),
        paths::your_theme(name),
        paths::default_theme(name),
        paths::package(name),
    ]
}

pub fn find(name: &str, file: &str) -> Option<PathBuf> {
    if !plain_name(name) || !inside(file) {
        return None;
    }
    folders(name)
        .into_iter()
        .map(|folder| folder.join(file))
        .find(|path| path.is_file())
}

struct Setting {
    key: String,
    value: String,
    path: PathBuf,
    line: usize,
}

pub struct Conf {
    name: String,
    file: String,
    settings: Vec<Setting>,
}

fn read_settings(path: &Path, settings: &mut Vec<Setting>) {
    let text = match fs::read_text(path, MOST) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn(format_args!("{} is left out: {error}", path.display()));
            return;
        }
    };
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            log::warn(format_args!(
                "{}:{}: {line} is left out: it has no =",
                path.display(),
                index + 1
            ));
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        settings.push(Setting {
            key: key.to_string(),
            value: value.trim().to_string(),
            path: path.to_path_buf(),
            line: index + 1,
        });
    }
}

fn number(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.bytes().try_fold(0u64, |total, digit| {
        total.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
    })
}

fn listed(words: &[&str]) -> String {
    match words {
        [] => String::from("nothing"),
        [only] => (*only).to_string(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

impl Conf {
    pub fn load(name: &str, file: &str) -> Conf {
        let mut settings = Vec::new();
        if plain_name(name) && inside(file) {
            for folder in [
                paths::package(name),
                paths::computer(name),
                paths::yours(name),
            ] {
                read_settings(&folder.join(file), &mut settings);
            }
        }
        Conf {
            name: name.to_string(),
            file: file.to_string(),
            settings,
        }
    }

    fn pick<T>(&self, key: &str, why: &str, take: impl Fn(&str) -> Option<T>) -> Option<T> {
        for setting in self
            .settings
            .iter()
            .rev()
            .filter(|setting| setting.key == key)
        {
            if let Some(value) = take(&setting.value) {
                return Some(value);
            }
            log::warn(format_args!(
                "{}:{}: {key}={} is left out: {why}",
                setting.path.display(),
                setting.line,
                setting.value
            ));
        }
        None
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.settings
            .iter()
            .rev()
            .find(|setting| setting.key == key)
            .map(|setting| setting.value.as_str())
    }

    pub fn number(&self, key: &str, range: RangeInclusive<u64>) -> Option<u64> {
        let why = format!(
            "{key} takes a whole number from {} to {}",
            range.start(),
            range.end()
        );
        self.pick(key, &why, |value| {
            number(value).filter(|found| range.contains(found))
        })
    }

    pub fn word(&self, key: &str, words: &[&str]) -> Option<String> {
        let why = format!("{key} takes {}", listed(words));
        self.pick(key, &why, |value| {
            words.contains(&value).then(|| value.to_string())
        })
    }

    pub fn yes(&self, key: &str) -> Option<bool> {
        let why = format!("{key} takes yes or no");
        self.pick(key, &why, |value| match value {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        })
    }

    pub fn keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = Vec::new();
        for setting in &self.settings {
            if !keys.contains(&setting.key.as_str()) {
                keys.push(&setting.key);
            }
        }
        keys
    }

    pub fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, what.to_string());
        if !plain_name(&self.name) || !inside(&self.file) {
            return Err(bad("this file has no place in the contract"));
        }
        if key.is_empty() || key.starts_with('#') || key.contains(['=', '\n', '\r', '\0']) {
            return Err(bad(
                "a key can't be empty, start with # or hold =, a new line or NUL",
            ));
        }
        if value.contains(['\n', '\r', '\0']) || value.trim() != value {
            return Err(bad(
                "a value can't hold a new line or NUL, or start or end with a space",
            ));
        }
        let path = paths::yours(&self.name).join(&self.file);
        let mut lines: Vec<String> = match fs::read_text(&path, MOST) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let line = format!("{key}={value}");
        let mine = lines.iter().rposition(|each| {
            each.split_once('=')
                .is_some_and(|(found, _)| found.trim() == key && !each.trim().starts_with('#'))
        });
        let at = match mine {
            Some(at) => {
                lines[at] = line;
                at
            }
            None => {
                lines.push(line);
                lines.len() - 1
            }
        };
        let mut text = lines.join("\n");
        text.push('\n');
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        fs::write(&path, text.as_bytes())?;
        self.settings
            .retain(|setting| !(setting.key == key && setting.path == path));
        self.settings.push(Setting {
            key: key.to_string(),
            value: value.to_string(),
            path,
            line: at + 1,
        });
        Ok(())
    }
}
