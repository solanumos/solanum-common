use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::{awk, paths};

const DEPTH: usize = 10;
const MOST: u64 = 16 << 20;
const LOCKED: char = '\u{1c}';
const LISTENS: &str = "NEW KEYS";
const ORDER: [&str; 4] = ["Super", "Ctrl", "Alt", "Shift"];
const BUTTONS: [(&str, &str); 7] = [
    ("button1", "Left button"),
    ("button2", "Middle button"),
    ("button3", "Right button"),
    ("button4", "Wheel up"),
    ("button5", "Wheel down"),
    ("button8", "Back button"),
    ("button9", "Forward button"),
];
const SPOKEN: [(&str, &str); 12] = [
    ("Return", "Enter"),
    ("Escape", "Esc"),
    ("XF86AudioRaiseVolume", "Volume up"),
    ("XF86AudioLowerVolume", "Volume down"),
    ("XF86AudioMute", "Mute"),
    ("XF86AudioMicMute", "Microphone mute"),
    ("XF86AudioPlay", "Play"),
    ("XF86AudioNext", "Next"),
    ("XF86AudioPrev", "Previous"),
    ("XF86MonBrightnessUp", "Brightness up"),
    ("XF86MonBrightnessDown", "Brightness down"),
    ("XF86PowerOff", "Power"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub chord: String,
    pub name: String,
    pub command: String,
    pub locked: bool,
}

impl fmt::Display for Binding {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}\t{}\t{}", self.chord, self.name, self.command)
    }
}

pub fn spoken(chord: &str) -> String {
    let (keys, when) = chord.split_at(chord.find(" (").unwrap_or(chord.len()));
    let word = |key| {
        let found = SPOKEN.iter().find(|(name, _)| *name == key);
        found.map_or(key, |(_, word)| *word)
    };
    let keys: Vec<&str> = keys.split('+').map(word).collect();
    keys.join("+") + when
}

fn path(bytes: &[u8]) -> &OsStr {
    OsStr::from_bytes(bytes)
}

fn readable(file: &[u8]) -> bool {
    let Ok(file) = CString::new(file) else {
        return false;
    };
    unsafe { libc::faccessat(libc::AT_FDCWD, file.as_ptr(), libc::R_OK, libc::AT_EACCESS) == 0 }
}

fn folder(file: &[u8]) -> bool {
    std::fs::metadata(path(file)).is_ok_and(|info| info.is_dir())
}

fn canonical(file: &[u8]) -> Option<Vec<u8>> {
    std::fs::canonicalize(path(file))
        .ok()
        .map(|real| real.into_os_string().into_vec())
}

#[derive(PartialEq)]
enum Glob {
    No,
    Yes,
    Escaped,
}

fn glob_kind(pattern: &[u8]) -> Glob {
    let mut open = false;
    let mut escaped = false;
    let mut at = 0;
    while at < pattern.len() {
        match pattern[at] {
            b'?' | b'*' => return Glob::Yes,
            b'[' => open = true,
            b']' if open => return Glob::Yes,
            b'+' | b'@' | b'!' if pattern.get(at + 1) == Some(&b'(') => return Glob::Yes,
            b'\\' if at + 1 < pattern.len() => {
                at += 1;
                escaped = true;
            }
            b'\\' => return Glob::No,
            _ => {}
        }
        at += 1;
    }
    if escaped { Glob::Escaped } else { Glob::No }
}

fn dequote(text: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(text.len());
    let mut bytes = text.iter();
    while let Some(&byte) = bytes.next() {
        if byte == b'\\' {
            match bytes.next() {
                Some(&next) => plain.push(next),
                None => break,
            }
        } else {
            plain.push(byte);
        }
    }
    plain
}

fn matching(pattern: &[u8], directory: &[u8]) -> Vec<Vec<u8>> {
    if pattern.is_empty() {
        return if folder(directory) {
            vec![Vec::new()]
        } else {
            Vec::new()
        };
    }
    if glob_kind(pattern) != Glob::Yes {
        let name = dequote(pattern);
        let mut full = directory.to_vec();
        full.push(b'/');
        full.extend_from_slice(&name);
        let there = folder(directory) && std::fs::symlink_metadata(path(&full)).is_ok();
        return if there { vec![name] } else { Vec::new() };
    }
    let Ok(wanted) = CString::new(pattern) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(path(directory)) else {
        return Vec::new();
    };
    let dot = pattern.starts_with(b".") || pattern.starts_with(b"\\.");
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().into_vec();
        if name.starts_with(b".") && !dot {
            continue;
        }
        let Ok(text) = CString::new(name.clone()) else {
            continue;
        };
        if unsafe { libc::fnmatch(wanted.as_ptr(), text.as_ptr(), libc::FNM_PERIOD) } == 0 {
            found.push(name);
        }
    }
    found
}

fn joined(directory: &[u8], name: &[u8]) -> Vec<u8> {
    let mut full = directory.to_vec();
    if !full.ends_with(b"/") {
        full.push(b'/');
    }
    full.extend_from_slice(name);
    full
}

fn glob(pattern: &[u8]) -> Vec<Vec<u8>> {
    let (directory, file) = match pattern.iter().rposition(|&byte| byte == b'/') {
        Some(at) => pattern.split_at(at + 1),
        None => (&pattern[..0], pattern),
    };
    if !directory.is_empty() && glob_kind(directory) == Glob::Yes {
        let mut found = Vec::new();
        for parent in glob(&directory[..directory.len() - 1]) {
            let place: &[u8] = if parent.is_empty() { b"." } else { &parent };
            for name in matching(file, place) {
                found.push(joined(&parent, &name));
            }
        }
        return found;
    }
    if file.is_empty() {
        return vec![directory.to_vec()];
    }
    let directory = dequote(directory);
    let place: &[u8] = if directory.is_empty() {
        b"."
    } else {
        &directory
    };
    matching(file, place)
        .into_iter()
        .map(|name| [directory.as_slice(), &name].concat())
        .collect()
}

fn space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

fn after<'a>(word: &str, line: &'a [u8]) -> Option<&'a [u8]> {
    let (first, rest) = line.trim_ascii().split_at_checked(word.len())?;
    let apart = rest.first().is_some_and(|&byte| space(byte));
    (apart && first.eq_ignore_ascii_case(word.as_bytes())).then(|| rest.trim_ascii_start())
}

fn refused(pattern: &[u8]) -> bool {
    let starts = |at: usize| {
        pattern
            .get(at)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
    };
    let mut at = 0;
    while let Some(&byte) = pattern.get(at) {
        at += 1;
        match byte {
            b'$' if pattern.get(at) == Some(&b'{') => {
                let length = pattern[at + 1..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                    .count();
                if !starts(at + 1) || pattern.get(at + 1 + length) != Some(&b'}') {
                    return true;
                }
                at += length + 2;
            }
            b'$' if pattern
                .get(at)
                .is_some_and(|byte| byte.is_ascii_digit() || b"$?#*@!-[".contains(byte)) =>
            {
                return true;
            }
            b'{' | b'}' | b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')' | b'`' => return true,
            _ => {}
        }
    }
    false
}

fn variables(text: &[u8]) -> Vec<u8> {
    let mut done = Vec::new();
    let mut rest = text;
    while let Some(dollar) = rest.iter().position(|&byte| byte == b'$') {
        let mut at = dollar + 1;
        if rest.get(at) == Some(&b'{') {
            at += 1;
        }
        if !rest
            .get(at)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            break;
        }
        let start = at;
        while rest
            .get(at)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            at += 1;
        }
        let name = path(&rest[start..at]);
        if rest.get(at) == Some(&b'}') {
            at += 1;
        }
        done.extend_from_slice(&rest[..dollar]);
        if let Some(value) = std::env::var_os(name) {
            done.extend_from_slice(value.as_bytes());
        }
        rest = &rest[at..];
    }
    done.extend_from_slice(rest);
    done
}

#[derive(Default)]
struct Expansion {
    seen: HashSet<Vec<u8>>,
    lines: Vec<Vec<u8>>,
    set: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Expansion {
    fn file(&mut self, file: &[u8], depth: usize) {
        let Ok(data) = crate::fs::read(std::path::Path::new(path(file)), MOST) else {
            return;
        };
        let mut pieces: Vec<&[u8]> = data.split(|&byte| byte == b'\n').collect();
        if pieces.last().is_some_and(|last| last.is_empty()) {
            pieces.pop();
        }
        for piece in pieces {
            let mut line: Vec<u8> = piece.iter().copied().filter(|&byte| byte != 0).collect();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            match after("include", &line) {
                Some(rest) if depth < DEPTH => self.include(file, rest, depth),
                _ => {
                    self.keep(&line);
                    self.lines.push(line);
                }
            }
        }
    }

    fn keep(&mut self, line: &[u8]) {
        let Some(rest) = after("set", line).filter(|rest| rest.starts_with(b"$")) else {
            return;
        };
        let end = rest.iter().position(|&byte| space(byte));
        let (name, value) = rest.split_at(end.unwrap_or(rest.len()));
        let value = self.replaced(value.trim_ascii_start());
        self.set.retain(|(each, _)| each != name);
        self.set.push((name.to_vec(), value));
        self.set.sort_by_key(|(name, _)| Reverse(name.len()));
    }

    fn replaced(&self, text: &[u8]) -> Vec<u8> {
        let mut done = Vec::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.iter().position(|&byte| byte == b'$') {
            done.extend_from_slice(&rest[..at]);
            rest = &rest[at..];
            let escaped = done.ends_with(b"\\") && !done.ends_with(b"\\\\");
            let mut set = self.set.iter().filter(|_| !escaped);
            let (value, length) = match set.find(|(name, _)| rest.starts_with(name)) {
                _ if !escaped && rest.starts_with(b"$$") => (b"$".as_slice(), 2),
                Some((name, value)) => (value.as_slice(), name.len()),
                None => (b"$".as_slice(), 1),
            };
            done.extend_from_slice(value);
            rest = &rest[length..];
        }
        done.extend_from_slice(rest);
        done
    }

    fn include(&mut self, file: &[u8], rest: &[u8], depth: usize) {
        let quote = |byte: &u8| matches!(byte, b'"' | b'\'');
        let rest = self.replaced(rest);
        let mut rest = rest.as_slice();
        if rest.first().is_some_and(quote) {
            rest = &rest[1..];
        }
        if rest.last().is_some_and(quote) {
            rest = &rest[..rest.len() - 1];
        }
        if refused(rest) {
            return;
        }
        let rest = match rest.strip_prefix(b"~") {
            Some(tail) => {
                let mut home = std::env::var_os("HOME").unwrap_or_default().into_vec();
                home.extend_from_slice(tail);
                home
            }
            None => rest.to_vec(),
        };
        let mut pattern = variables(&rest);
        if !pattern.starts_with(b"/") {
            let cut = file.iter().rposition(|&byte| byte == b'/');
            let mut full = file[..cut.unwrap_or(file.len())].to_vec();
            full.push(b'/');
            full.extend_from_slice(&pattern);
            pattern = full;
        }
        let mut found = glob(&pattern);
        found.sort();
        for found in found {
            let Some(real) = canonical(&found) else {
                continue;
            };
            let plain = std::fs::metadata(path(&real)).is_ok_and(|info| info.is_file());
            if plain && readable(&real) && self.seen.insert(real.clone()) {
                self.file(&real, depth + 1);
            }
        }
    }
}

enum Key {
    Unset,
    Input(String),
    Text(String),
}

impl Key {
    fn shown(&self) -> &str {
        match self {
            Key::Unset => "",
            Key::Input(text) | Key::Text(text) => text,
        }
    }

    fn number(&self) -> Option<f64> {
        match self {
            Key::Unset => Some(0.0),
            Key::Input(text) => awk::numeric(text),
            Key::Text(_) => None,
        }
    }

    fn compare(&self, number: f64) -> Option<std::cmp::Ordering> {
        match self.number() {
            Some(value) => value.partial_cmp(&number),
            None => Some(self.shown().as_bytes().cmp(awk::text(number).as_bytes())),
        }
    }

    fn value(&self) -> f64 {
        self.number().unwrap_or_else(|| awk::value(self.shown()))
    }
}

fn code(key: &Key) -> String {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let is = |number: f64, wanted: &[std::cmp::Ordering]| {
        key.compare(number)
            .is_some_and(|order| wanted.contains(&order))
    };
    if is(19.0, &[Equal]) {
        String::from("0")
    } else if is(10.0, &[Equal, Greater]) && is(18.0, &[Less, Equal]) {
        awk::text(key.value() - 9.0)
    } else if is(49.0, &[Equal]) {
        String::from("`")
    } else {
        format!("code {}", key.shown())
    }
}

#[derive(Default)]
struct Keys {
    vars: HashMap<String, String>,
    name: String,
    listens: bool,
    ids: Vec<String>,
    seen: HashSet<String>,
    names: HashMap<String, String>,
    commands: HashMap<String, String>,
    dropped: HashMap<String, bool>,
}

fn blank(character: char) -> bool {
    character == ' ' || character == '\t'
}

fn word_off(text: &str) -> &str {
    if text.is_empty() || text.starts_with(blank) {
        return text;
    }
    let rest = text.trim_start_matches(|character| !blank(character));
    rest.trim_start_matches(blank)
}

fn set_value(record: &str) -> Option<&str> {
    let rest = record.get(3..)?;
    let gap = rest.len() - rest.trim_start_matches(blank).len();
    if gap == 0 {
        return None;
    }
    let rest = &rest[gap..];
    let name = rest.len() - rest.trim_start_matches(|character| !blank(character)).len();
    if name == 0 {
        return None;
    }
    let rest = &rest[name..];
    let gap = rest.len() - rest.trim_start_matches(blank).len();
    if gap == 0 {
        return None;
    }
    Some(&rest[gap..])
}

impl Keys {
    fn record(&mut self, line: &str) {
        let record = line.trim_start_matches(blank);
        let fields: Vec<&str> = record
            .split([' ', '\t', '\n'])
            .filter(|field| !field.is_empty())
            .collect();
        let field = |at: usize| fields.get(at - 1).copied().unwrap_or("");
        if let Some(name) = record.strip_prefix("#:") {
            self.name = name.trim_start_matches(blank).to_string();
            return;
        }
        let first = field(1).to_ascii_lowercase();
        if first == "mode" {
            self.listens = record.split('"').nth(1) == Some(LISTENS);
        }
        if self.listens {
            self.listens = first != "}";
            self.name.clear();
            return;
        }
        if first == "set" && field(2).starts_with('$') {
            let value = set_value(record).unwrap_or(record);
            self.vars.insert(field(2).to_string(), value.to_string());
        }
        let kind = first.strip_prefix("un").unwrap_or(&first);
        if matches!(kind, "bindsym" | "bindcode" | "bindgesture") {
            let mut at = 2;
            let mut flags = String::new();
            while field(at).starts_with("--") {
                flags.push(' ');
                flags.push_str(field(at));
                at += 1;
            }
            let mut command = record;
            for _ in 0..at {
                command = word_off(command);
            }
            let gone = first.starts_with("un");
            self.take(kind, field(at), &flags, command, gone);
        }
        if first == "floating_modifier" {
            let chord = format!("{}+Drag", field(2));
            self.take("bindsym", &chord, "", "", false);
        }
        self.name.clear();
    }

    fn canon(&self, kind: &str, chord: &str, flags: &str) -> String {
        let parts: Vec<&str> = if chord.is_empty() {
            Vec::new()
        } else {
            chord.split('+').collect()
        };
        let mut held: Vec<&str> = Vec::new();
        let mut key = Key::Unset;
        for (at, &part) in parts.iter().enumerate() {
            let (text, input) = match self.vars.get(part) {
                Some(value) => (value.as_str(), false),
                None => (part, true),
            };
            if at + 1 < parts.len() {
                let text = match text {
                    "Mod4" | "Super" => "Super",
                    "Control" | "Ctrl" => "Ctrl",
                    "Mod1" | "Alt" => "Alt",
                    other => other,
                };
                held.push(text);
            } else if input {
                key = Key::Input(text.to_string());
            } else {
                key = Key::Text(text.to_string());
            }
        }
        let shown = key.shown();
        let pieces: Vec<&str> = if shown.is_empty() {
            Vec::new()
        } else {
            shown.split(':').collect()
        };
        let button = BUTTONS.iter().find(|(name, _)| *name == shown);
        let key = if kind == "bindgesture" && pieces.len() == 3 {
            format!("{}-finger {} {}", pieces[1], pieces[0], pieces[2])
        } else if kind == "bindcode" {
            code(&key)
        } else if let Some((_, label)) = button {
            label.to_string()
        } else if shown == "Super_L" || shown == "Super_R" {
            String::from("Super")
        } else if shown.starts_with(|character: char| character.is_ascii_lowercase()) {
            format!("{}{}", shown[..1].to_ascii_uppercase(), &shown[1..])
        } else {
            shown.to_string()
        };
        let mut text = String::new();
        for name in ORDER {
            if held.contains(&name) {
                text.push_str(name);
                text.push('+');
            }
        }
        let mut extra: Vec<&str> = Vec::new();
        for &name in &held {
            if !ORDER.contains(&name) && !extra.contains(&name) {
                extra.push(name);
                text.push_str(name);
                text.push('+');
            }
        }
        text.push_str(&key);
        if flags.contains("--release") {
            text.push_str(" (release)");
        }
        text
    }

    fn take(&mut self, kind: &str, chord: &str, flags: &str, command: &str, gone: bool) {
        let mut id = self.canon(kind, chord, flags);
        if flags.contains("--locked") {
            id.push(LOCKED);
        }
        if self.seen.insert(id.clone()) {
            self.ids.push(id.clone());
        }
        self.names.insert(id.clone(), self.name.clone());
        self.commands.insert(id.clone(), command.to_string());
        self.dropped.insert(id, gone);
    }

    fn list(self) -> Vec<Binding> {
        let gone = |id: &str| self.dropped.get(id).copied().unwrap_or(false);
        let mut list = Vec::new();
        for id in &self.ids {
            if gone(id) {
                continue;
            }
            let mut chord = id.clone();
            let locked = chord.ends_with(LOCKED);
            if locked {
                chord.pop();
                if self.seen.contains(&chord) && !gone(&chord) {
                    chord.push_str(" (locked)");
                }
            }
            let command = self.commands.get(id).cloned().unwrap_or_default();
            let name = match self.names.get(id) {
                Some(name) if !name.is_empty() => name.clone(),
                _ => command.clone(),
            };
            list.push(Binding {
                chord,
                name,
                command,
                locked,
            });
        }
        list
    }
}

pub fn bindings() -> Vec<Binding> {
    let config = format!("{}/desktop/config", paths::SHARE).into_bytes();
    if !readable(&config) {
        return Vec::new();
    }
    let Some(real) = canonical(&config) else {
        return Vec::new();
    };
    let mut expansion = Expansion {
        seen: HashSet::from([real]),
        ..Expansion::default()
    };
    expansion.file(&config, 0);
    let mut keys = Keys::default();
    for line in &expansion.lines {
        keys.record(&String::from_utf8_lossy(line));
    }
    keys.list()
}
