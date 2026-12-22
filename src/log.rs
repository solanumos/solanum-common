use std::fmt::Display;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ::log::{Level, LevelFilter, Log, Metadata, Record};
use systemd_journal_logger::JournalLog;

const JOURNAL: &str = "/run/systemd/journal/socket";
const SECRETS: [&str; 8] = [
    "psk",
    "password",
    "passphrase",
    "secret",
    "wep-key",
    "private-key",
    "privatekey",
    "preshared",
];
const MODHEX: &[u8] = b"cbdefghijklnrtuv";
const HIDDEN: &str = "(hidden)";
const UNREAD: &str = "failed printing to ";
const CLOSED: &str = "Broken pipe";
const READER_LEFT: i32 = 141;

static STARTED: OnceLock<String> = OnceLock::new();
static JOURNALED: AtomicBool = AtomicBool::new(false);

struct Stderr {
    name: String,
}

impl Log for Stderr {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let _ = writeln!(std::io::stderr().lock(), "{}: {}", self.name, record.args());
        }
    }

    fn flush(&self) {}
}

fn identifier(name: &str) -> String {
    if name.starts_with("solanum") {
        name.to_string()
    } else {
        format!("solanum-{name}")
    }
}

fn end_with_the_reader() {
    let told = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |why| {
        let words = why.payload().downcast_ref::<String>();
        let closed = words.is_some_and(|words| words.starts_with(UNREAD) && words.contains(CLOSED));
        if closed {
            std::process::exit(READER_LEFT);
        }
        told(why);
    }));
}

fn install(name: &str) -> String {
    end_with_the_reader();
    let name = identifier(name);
    let journal = if Path::new(JOURNAL).exists() {
        JournalLog::new().ok()
    } else {
        None
    };
    let installed = match journal {
        Some(journal) => journal
            .with_syslog_identifier(name.clone())
            .install()
            .inspect(|_| JOURNALED.store(true, Ordering::Relaxed)),
        None => ::log::set_boxed_logger(Box::new(Stderr { name: name.clone() })),
    };
    if installed.is_ok() {
        ::log::set_max_level(LevelFilter::Info);
    }
    name
}

pub fn start(name: &str) {
    STARTED.get_or_init(|| install(name));
}

fn started() -> &'static str {
    STARTED.get_or_init(|| {
        let program = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        install(if program.is_empty() {
            "solanum"
        } else {
            &program
        })
    })
}

pub fn info(text: impl Display) {
    started();
    ::log::info!("{text}");
}

pub fn warn(text: impl Display) {
    started();
    ::log::warn!("{text}");
}

pub fn error(text: impl Display) {
    started();
    ::log::error!("{text}");
}

pub(crate) fn journal(text: impl Display) {
    started();
    if JOURNALED.load(Ordering::Relaxed) {
        ::log::warn!("{text}");
    }
}

fn modhex(bytes: &[u8], at: usize, count: usize) -> bool {
    bytes
        .get(at..at + count)
        .is_some_and(|run| run.iter().all(|byte| MODHEX.contains(byte)))
}

fn blanks(bytes: &[u8], mut at: usize) -> usize {
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    at
}

fn key_at(bytes: &[u8], start: usize) -> Option<usize> {
    if modhex(bytes, start, 8) {
        let mut at = start + 8;
        let mut whole = true;
        for _ in 0..7 {
            if bytes.get(at) != Some(&b'-') {
                whole = false;
                break;
            }
            at = blanks(bytes, at + 1);
            let mut next = at;
            if bytes.get(next) == Some(&b'\r') {
                next += 1;
            }
            if bytes.get(next) == Some(&b'\n') {
                at = blanks(bytes, next + 1);
            }
            if !modhex(bytes, at, 8) {
                whole = false;
                break;
            }
            at += 8;
        }
        if whole {
            return Some(at);
        }
    }
    modhex(bytes, start, 64).then_some(start + 64)
}

fn hide_keys(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut kept = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match key_at(bytes, at) {
            Some(end) => {
                kept.extend_from_slice(HIDDEN.as_bytes());
                at = end;
            }
            None => {
                kept.push(bytes[at]);
                at += 1;
            }
        }
    }
    match String::from_utf8(kept) {
        Ok(text) => text,
        Err(bad) => String::from_utf8_lossy(bad.as_bytes()).into_owned(),
    }
}

fn hide_secrets(text: &str) -> String {
    let mut hidden = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let found = SECRETS
            .iter()
            .filter_map(|secret| lower.find(secret).map(|at| (at, at + secret.len())))
            .min();
        let Some((_, end)) = found else {
            hidden.push_str(line);
            continue;
        };
        hidden.push_str(&line[..end]);
        hidden.push(' ');
        hidden.push_str(HIDDEN);
        if line.ends_with('\n') {
            hidden.push('\n');
        }
    }
    hidden
}

pub fn redact(text: &str) -> String {
    hide_secrets(&hide_keys(text))
}
