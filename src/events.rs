use std::borrow::Cow;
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

pub fn clean(text: &str) -> Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .filter_map(|letter| match letter {
                letter if letter.is_ascii_whitespace() => Some(' '),
                letter if letter.is_control() => None,
                letter => Some(letter),
            })
            .collect(),
    )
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

    pub fn parse(line: &str) -> Option<Event> {
        let Value::Object(object) = serde_json::from_str::<Value>(line.trim()).ok()? else {
            return None;
        };
        let kind = Kind::named(object.get("kind")?.as_str()?)?;
        let text = match object.get("text") {
            None | Some(Value::Null) => "",
            Some(text) => text.as_str()?,
        };
        let items = match object.get("items") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(|item| clean(item).into_owned()))
                .collect::<Option<Vec<String>>>()?,
            Some(_) => return None,
        };
        let number = |key: &str| match object.get(key) {
            None | Some(Value::Null) => Some(0),
            Some(value) => value.as_u64(),
        };
        let (done, total) = match kind {
            Kind::Progress => (number("done")?, number("total")?),
            _ => (0, 0),
        };
        Some(Event {
            kind,
            text: clean(text).into_owned(),
            items,
            done: done.min(total),
            total,
        })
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
