use std::fmt;
use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

static SPEAKING: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Rule,
    Ok,
    Warn,
    Fail,
    Skip,
    Busy,
    Done,
    Note,
    Log,
    Choose,
    Input,
    Password,
    Result,
    Progress,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    pub text: String,
    pub items: Vec<String>,
    pub done: u64,
    pub total: u64,
}

impl Kind {
    pub const ALL: [Kind; 15] = [
        Kind::Text,
        Kind::Rule,
        Kind::Ok,
        Kind::Warn,
        Kind::Fail,
        Kind::Skip,
        Kind::Busy,
        Kind::Done,
        Kind::Note,
        Kind::Log,
        Kind::Choose,
        Kind::Input,
        Kind::Password,
        Kind::Result,
        Kind::Progress,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Rule => "rule",
            Kind::Ok => "ok",
            Kind::Warn => "warn",
            Kind::Fail => "fail",
            Kind::Skip => "skip",
            Kind::Busy => "busy",
            Kind::Done => "done",
            Kind::Note => "note",
            Kind::Log => "log",
            Kind::Choose => "choose",
            Kind::Input => "input",
            Kind::Password => "password",
            Kind::Result => "result",
            Kind::Progress => "progress",
        }
    }

    pub fn named(word: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.word() == word)
    }

    pub fn asks(self) -> bool {
        matches!(self, Kind::Choose | Kind::Input | Kind::Password)
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(self.word())
    }
}

impl Event {
    pub fn new(kind: Kind, text: &str) -> Event {
        Event {
            kind,
            text: text.to_string(),
            items: Vec::new(),
            done: 0,
            total: 0,
        }
    }

    pub fn progress(text: &str, done: u64, total: u64) -> Event {
        Event {
            done: done.min(total),
            total,
            ..Event::new(Kind::Progress, text)
        }
    }

    pub fn with(mut self, items: &[&str]) -> Event {
        self.items = items.iter().map(|item| item.to_string()).collect();
        self
    }

    pub fn line(&self) -> String {
        let mut object = Map::new();
        object.insert("kind".to_string(), Value::from(self.kind.word()));
        object.insert("text".to_string(), Value::from(self.text.as_str()));
        if !self.items.is_empty() {
            object.insert("items".to_string(), Value::from(self.items.clone()));
        }
        if self.kind == Kind::Progress {
            object.insert("done".to_string(), Value::from(self.done));
            object.insert("total".to_string(), Value::from(self.total));
        }
        Value::Object(object).to_string()
    }
}

impl fmt::Display for Event {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&self.line())
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn speak(event: &Event) {
    let mut line = event.line();
    line.push('\n');
    let _speaking = locked(&SPEAKING);
    let mut out = io::stdout().lock();
    let _ = out.write_all(line.as_bytes()).and_then(|()| out.flush());
}

pub fn send(event: &Event) {
    speak(event);
}
