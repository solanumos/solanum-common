use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::{awk, paths};

const DEPTH: usize = 10;
const LINKS: usize = 40;
const MOST: u64 = 16 << 20;
const LOCKED: char = '\u{1c}';
const ORDER: [&str; 4] = ["Super", "Ctrl", "Alt", "Shift"];
const SIZES: [usize; 6] = [13, 127, 1021, 8191, 16381, 32749];
const BUTTONS: [(&str, &str); 7] = [
    ("button1", "Left button"),
    ("button2", "Middle button"),
    ("button3", "Right button"),
    ("button4", "Wheel up"),
    ("button5", "Wheel down"),
    ("button8", "Back button"),
    ("button9", "Forward button"),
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

fn push(pending: &mut Vec<Vec<u8>>, text: &[u8]) {
    if text.len() > 1 && text.ends_with(b"/") {
        pending.push(b".".to_vec());
    }
    for part in text.rsplit(|&byte| byte == b'/') {
        if !part.is_empty() {
            pending.push(part.to_vec());
        }
    }
}

fn canonical(file: &[u8]) -> Option<Vec<u8>> {
    let mut pending: Vec<Vec<u8>> = Vec::new();
    let mut done = if file.starts_with(b"/") {
        Vec::new()
    } else {
        std::env::current_dir().ok()?.into_os_string().into_vec()
    };
    push(&mut pending, file);
    let mut links = 0;
    while let Some(part) = pending.pop() {
        if part == b"." {
            continue;
        }
        if part == b".." {
            let cut = done.iter().rposition(|&byte| byte == b'/').unwrap_or(0);
            done.truncate(cut);
            continue;
        }
        let mut next = done.clone();
        next.push(b'/');
        next.extend_from_slice(&part);
        let more = !pending.is_empty();
        match std::fs::symlink_metadata(path(&next)) {
            Ok(info) if info.file_type().is_symlink() => {
                links += 1;
                if links > LINKS {
                    return None;
                }
                let target = std::fs::read_link(path(&next))
                    .ok()?
                    .into_os_string()
                    .into_vec();
                if target.starts_with(b"/") {
                    done.clear();
                }
                push(&mut pending, &target);
            }
            Ok(info) => {
                if more && !info.is_dir() {
                    return None;
                }
                done = next;
            }
            Err(error) => {
                if more || error.kind() != std::io::ErrorKind::NotFound {
                    return None;
                }
                done = next;
            }
        }
    }
    if done.is_empty() {
        done.push(b'/');
    }
    Some(done)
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
    found.reverse();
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

fn include(line: &[u8]) -> Option<&[u8]> {
    let start = line.iter().position(|&byte| !space(byte))?;
    let rest = line[start..].strip_prefix(b"include")?;
    let gap = rest.iter().take_while(|&&byte| space(byte)).count();
    if gap == 0 {
        return None;
    }
    let rest = &rest[gap..];
    let end = rest.iter().rposition(|&byte| !space(byte))?;
    Some(&rest[..=end])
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

struct Stop;

struct Expansion {
    seen: HashSet<Vec<u8>>,
    lines: Vec<Vec<u8>>,
}

impl Expansion {
    fn file(&mut self, file: &[u8], depth: usize) -> Result<(), Stop> {
        let Ok(data) = crate::fs::read(std::path::Path::new(path(file)), MOST) else {
            return Ok(());
        };
        let mut pieces: Vec<&[u8]> = data.split(|&byte| byte == b'\n').collect();
        if pieces.last().is_some_and(|last| last.is_empty()) {
            pieces.pop();
        }
        for piece in pieces {
            let line: Vec<u8> = piece.iter().copied().filter(|&byte| byte != 0).collect();
            match include(&line) {
                Some(rest) if depth < DEPTH => self.include(file, rest, depth)?,
                _ => self.lines.push(line),
            }
        }
        Ok(())
    }

    fn include(&mut self, file: &[u8], rest: &[u8], depth: usize) -> Result<(), Stop> {
        let quote = |byte: &u8| matches!(byte, b'"' | b'\'');
        let mut rest = rest;
        if rest.first().is_some_and(quote) {
            rest = &rest[1..];
        }
        if rest.last().is_some_and(quote) {
            rest = &rest[..rest.len() - 1];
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
        for found in glob(&pattern) {
            let real = canonical(&found).ok_or(Stop)?;
            let plain = std::fs::metadata(path(&real)).is_ok_and(|info| info.is_file());
            if plain && readable(&real) && self.seen.insert(real) {
                self.file(&found, depth + 1)?;
            }
        }
        Ok(())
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

fn integer(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_digit() && first != b'-' {
        return None;
    }
    if bytes.len() > 1 && (first == b'0' || bytes.starts_with(b"-0")) {
        return None;
    }
    if bytes[1..].iter().any(|byte| !byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn hash(text: &str) -> usize {
    let code = text.bytes().fold(0u32, |code, byte| {
        (byte as i8 as i32 as u32).wrapping_add(code.wrapping_mul(65599))
    });
    code as usize
}

fn hashed(keys: &[&str]) -> Vec<String> {
    let mut size = SIZES[0];
    let mut buckets: Vec<Vec<&str>> = vec![Vec::new(); size];
    let mut count = 0;
    for &key in keys {
        if buckets.iter().any(|bucket| bucket.contains(&key)) {
            continue;
        }
        count += 1;
        if count / size > 2 {
            if let Some(&bigger) = SIZES.iter().find(|&&each| each > size) {
                let mut grown: Vec<Vec<&str>> = vec![Vec::new(); bigger];
                for old in &buckets {
                    for &each in old {
                        grown[hash(each) % bigger].insert(0, each);
                    }
                }
                buckets = grown;
                size = bigger;
            }
        }
        buckets[hash(key) % size].insert(0, key);
    }
    buckets.concat().into_iter().map(String::from).collect()
}

fn listed(keys: &[&str]) -> Vec<String> {
    if keys.first().and_then(|first| integer(first)).is_none() {
        return hashed(keys);
    }
    let words: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|key| integer(key).is_none())
        .collect();
    let mut numbers: Vec<(i64, &str)> = keys
        .iter()
        .filter_map(|key| integer(key).map(|number| (number, *key)))
        .collect();
    numbers.sort();
    numbers.dedup();
    let mut order = hashed(&words);
    order.extend(numbers.into_iter().map(|(_, key)| key.to_string()));
    order
}

#[derive(Default)]
struct Keys {
    vars: HashMap<String, String>,
    name: String,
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
    let rest = record.strip_prefix("set")?;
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
        if field(1) == "set" && field(2).starts_with('$') {
            let value = set_value(record).unwrap_or(record);
            self.vars.insert(field(2).to_string(), value.to_string());
        }
        let kind = field(1).strip_prefix("un").unwrap_or(field(1));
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
            let gone = field(1).starts_with("un");
            self.take(kind, field(at), &flags, command, gone);
        }
        if field(1) == "floating_modifier" {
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
        for name in listed(&held) {
            if !ORDER.contains(&name.as_str()) {
                text.push_str(&name);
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
        lines: Vec::new(),
    };
    let _ = expansion.file(&config, 0);
    let mut keys = Keys::default();
    for line in &expansion.lines {
        keys.record(&String::from_utf8_lossy(line));
    }
    keys.list()
}
