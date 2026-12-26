use std::borrow::Cow;
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::run::{self, Limit, Watcher};
use crate::words::t;

const LINE: usize = 64 * 1024;
const ERRORS: usize = 16 * 1024;
const QUEUED: usize = 1024;
const GRACE: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(100);

static OUT: AtomicI32 = AtomicI32::new(1);
static IN: AtomicI32 = AtomicI32::new(0);
static HELD: AtomicUsize = AtomicUsize::new(0);
static LISTENER: OnceLock<Listener> = OnceLock::new();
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
    pub leave: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Given(String),
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ending {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub stopped: bool,
    pub left: bool,
    pub errors: String,
}

#[derive(Debug)]
pub struct Hold(());

pub struct Events {
    events: Receiver<Event>,
    runner: Option<JoinHandle<Ending>>,
    stdin: Arc<Mutex<Option<File>>>,
    stop: Arc<AtomicBool>,
    id: u32,
    ending: Option<Ending>,
    pub(crate) pkexec: bool,
    pub(crate) spoke: bool,
}

#[derive(Default)]
pub(crate) struct Lines {
    line: Vec<u8>,
}

struct Reader {
    lines: Lines,
    sender: SyncSender<Event>,
    waiting: VecDeque<Event>,
    errors: Vec<u8>,
    stdin: Arc<Mutex<Option<File>>>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct Heard {
    answers: VecDeque<String>,
    asking: bool,
    stopped: bool,
    closed: bool,
}

struct Listener {
    heard: Mutex<Heard>,
    changed: Condvar,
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
            leave: String::new(),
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

    pub fn or(mut self, leave: &str) -> Event {
        self.leave = leave.to_string();
        self
    }

    pub fn line(&self) -> String {
        let mut object = Map::new();
        object.insert("kind".to_string(), Value::from(self.kind.word()));
        object.insert("text".to_string(), Value::from(self.text.as_str()));
        if !self.items.is_empty() {
            object.insert("items".to_string(), Value::from(self.items.clone()));
        }
        if !self.leave.is_empty() {
            object.insert("leave".to_string(), Value::from(self.leave.as_str()));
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
        let words = |key: &str| match object.get(key) {
            None | Some(Value::Null) => Some(""),
            Some(words) => words.as_str(),
        };
        let (text, leave) = (words("text")?, words("leave")?);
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
            leave: clean(leave).into_owned(),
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

impl Answer {
    pub fn text(&self) -> Option<&str> {
        match self {
            Answer::Given(text) => Some(text),
            Answer::Stopped => None,
        }
    }
}

impl Ending {
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

impl fmt::Display for Ending {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let said = if self.timed_out {
            t("It took longer than its time limit", &[])
        } else if self.left {
            let left = "It was told to stop, but it's still finishing what it began";
            t(left, &[])
        } else if self.stopped {
            t("It was stopped", &[])
        } else if let Some(code) = self.code {
            t("It ended with code %d", &[&code])
        } else if let Some(signal) = self.signal {
            t("It was ended by signal %d", &[&signal])
        } else {
            t("It ended without saying how", &[])
        };
        formatter.write_str(&said)
    }
}

impl Error for Ending {}

pub fn hold() -> Hold {
    HELD.fetch_add(1, Ordering::SeqCst);
    Hold(())
}

pub fn held() -> bool {
    HELD.load(Ordering::SeqCst) > 0
}

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.fetch_sub(1, Ordering::SeqCst);
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lines {
    pub(crate) fn feed(&mut self, data: &[u8], each: &mut dyn FnMut(&[u8])) {
        for piece in data.split_inclusive(|byte| *byte == b'\n') {
            let (body, ended) = match piece.strip_suffix(b"\n") {
                Some(body) => (body, true),
                None => (piece, false),
            };
            let room = LINE.saturating_sub(self.line.len());
            self.line.extend_from_slice(&body[..body.len().min(room)]);
            if ended {
                self.end(each);
            }
        }
    }

    pub(crate) fn end(&mut self, each: &mut dyn FnMut(&[u8])) {
        let mut line = std::mem::take(&mut self.line);
        while line.last() == Some(&b'\r') {
            line.pop();
        }
        if !line.is_empty() {
            each(&line);
        }
    }
}

fn channel(fd: &AtomicI32) -> ManuallyDrop<File> {
    ManuallyDrop::new(unsafe { File::from_raw_fd(fd.load(Ordering::SeqCst)) })
}

pub(crate) fn private() -> io::Result<()> {
    let null = File::open("/dev/null")?;
    let out = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3) };
    let input = unsafe { libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3) };
    if out < 0
        || input < 0
        || unsafe { libc::dup2(2, 1) } < 0
        || unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    OUT.store(out, Ordering::SeqCst);
    IN.store(input, Ordering::SeqCst);
    Ok(())
}

fn listener() -> &'static Listener {
    let mut fresh = false;
    let listener = LISTENER.get_or_init(|| {
        fresh = true;
        Listener {
            heard: Mutex::new(Heard::default()),
            changed: Condvar::new(),
        }
    });
    if fresh {
        let listening = thread::Builder::new()
            .name("events".to_string())
            .spawn(move || listen(listener));
        if listening.is_err() {
            let mut heard = locked(&listener.heard);
            heard.closed = true;
            heard.stopped = true;
        }
    }
    listener
}

fn listen(listener: &Listener) {
    let mut input = channel(&IN);
    let mut lines = Lines::default();
    let mut chunk = vec![0u8; 4096];
    loop {
        let count = match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        lines.feed(&chunk[..count], &mut |line| heard(listener, line));
    }
    let mut heard = locked(&listener.heard);
    heard.closed = true;
    heard.stopped |= piped();
    listener.changed.notify_all();
}

fn heard(listener: &Listener, line: &[u8]) {
    let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let mut heard = locked(&listener.heard);
    match object.get("kind").and_then(Value::as_str) {
        Some("stop") => heard.stopped = true,
        Some("answer") if heard.asking => {
            let text = object.get("text").and_then(Value::as_str).unwrap_or("");
            heard.answers.push_back(text.to_string());
        }
        _ => return,
    }
    listener.changed.notify_all();
}

fn piped() -> bool {
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(IN.load(Ordering::SeqCst), &mut status) } != 0 {
        return false;
    }
    matches!(
        status.st_mode & libc::S_IFMT,
        libc::S_IFIFO | libc::S_IFSOCK
    )
}

fn speak(event: &Event) {
    let mut line = event.line();
    line.push('\n');
    let _speaking = locked(&SPEAKING);
    if OUT.load(Ordering::SeqCst) == 1 {
        let mut out = io::stdout().lock();
        let _ = out.write_all(line.as_bytes()).and_then(|()| out.flush());
    } else {
        let _ = channel(&OUT).write_all(line.as_bytes());
    }
}

pub fn send(event: &Event) {
    listener();
    speak(event);
}

pub fn ask(event: &Event) -> Answer {
    let listener = listener();
    {
        let mut heard = locked(&listener.heard);
        if heard.stopped || heard.closed {
            return Answer::Stopped;
        }
        heard.answers.clear();
        heard.asking = true;
    }
    speak(event);
    let mut heard = locked(&listener.heard);
    loop {
        while let Some(answer) = heard.answers.pop_front() {
            let fits = event.kind != Kind::Choose
                || event.items.is_empty()
                || event.items.contains(&answer);
            if fits {
                heard.asking = false;
                return Answer::Given(answer);
            }
        }
        if heard.stopped || heard.closed {
            heard.asking = false;
            return Answer::Stopped;
        }
        heard = listener
            .changed
            .wait(heard)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

pub fn stopped() -> bool {
    locked(&listener().heard).stopped
}

pub(crate) fn stop_here() {
    let listener = listener();
    locked(&listener.heard).stopped = true;
    listener.changed.notify_all();
}

pub fn relay(mut events: Events) -> Result<(), Ending> {
    let mut passed = false;
    loop {
        if !passed && stopped() {
            passed = true;
            events.stop();
        }
        match events.wait(TICK) {
            Some(event) if event.kind.asks() => match ask(&event) {
                Answer::Given(text) => {
                    let _ = events.answer(&text);
                }
                Answer::Stopped => {
                    passed = true;
                    events.stop();
                }
            },
            Some(event) => send(&event),
            None if events.ended() => break,
            None => {}
        }
    }
    let ending = events.end();
    if ending.ok() { Ok(()) } else { Err(ending) }
}

fn write(stdin: &Mutex<Option<File>>, line: &str) -> io::Result<()> {
    let mut stdin = locked(stdin);
    let Some(input) = stdin.as_mut() else {
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "the program no longer reads",
        ));
    };
    let written = input.write_all(format!("{line}\n").as_bytes());
    if written
        .as_ref()
        .is_err_and(|error| error.kind() != io::ErrorKind::WouldBlock)
    {
        *stdin = None;
    }
    written
}

impl Watcher for Reader {
    fn heard(&mut self, pipe: usize, data: &[u8]) -> bool {
        if pipe == 0 {
            let waiting = &mut self.waiting;
            self.lines.feed(data, &mut |line| {
                let line = String::from_utf8_lossy(line);
                if !line.trim().is_empty() {
                    let event =
                        Event::parse(&line).unwrap_or_else(|| Event::new(Kind::Log, &clean(&line)));
                    waiting.push_back(event);
                }
            });
        } else {
            self.errors.extend_from_slice(data);
            let extra = self.errors.len().saturating_sub(ERRORS);
            self.errors.drain(..extra);
        }
        false
    }

    fn full(&mut self) -> bool {
        while let Some(event) = self.waiting.pop_front() {
            match self.sender.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Full(event)) => {
                    self.waiting.push_front(event);
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => self.waiting.clear(),
            }
        }
        false
    }

    fn stopped(&mut self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn ask(&mut self) -> Option<Duration> {
        let _ = write(&self.stdin, r#"{"kind":"stop"}"#);
        Some(GRACE)
    }
}

impl Reader {
    fn run(mut self, child: Child, limit: Duration) -> Ending {
        let ended = Limit::of(limit).follow(child, None, &mut self);
        let waiting = &mut self.waiting;
        self.lines.end(&mut |line| {
            let line = String::from_utf8_lossy(line);
            waiting.push_back(
                Event::parse(&line).unwrap_or_else(|| Event::new(Kind::Log, &clean(&line))),
            );
        });
        for event in self.waiting.drain(..) {
            if self.sender.send(event).is_err() {
                break;
            }
        }
        *locked(&self.stdin) = None;
        let mut errors = String::from_utf8_lossy(&self.errors).trim().to_string();
        let ended = ended.unwrap_or_else(|error| {
            errors = error.to_string();
            run::Ended::default()
        });
        Ending {
            code: ended.code,
            signal: ended.signal,
            timed_out: ended.timed_out,
            stopped: ended.stopped || ended.timed_out || self.stop.load(Ordering::SeqCst),
            left: ended.left,
            errors,
        }
    }
}

impl Events {
    pub fn spawn(program: &str, args: &[&str], limit: Duration) -> io::Result<Events> {
        let mut command = Command::new(program);
        command.args(args).process_group(0);
        Events::start(command, limit)
    }

    pub(crate) fn start(mut command: Command, limit: Duration) -> io::Result<Events> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let id = child.id();
        let stdin = child
            .stdin
            .take()
            .map(|pipe| File::from(OwnedFd::from(pipe)));
        if let Some(pipe) = &stdin {
            run::nonblocking(pipe.as_raw_fd())?;
        }
        let stdin = Arc::new(Mutex::new(stdin));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, events) = mpsc::sync_channel(QUEUED);
        let reader = Reader {
            lines: Lines::default(),
            sender,
            waiting: VecDeque::new(),
            errors: Vec::new(),
            stdin: Arc::clone(&stdin),
            stop: Arc::clone(&stop),
        };
        let runner = thread::Builder::new()
            .name("events-run".to_string())
            .spawn(move || reader.run(child, limit))?;
        Ok(Events {
            events,
            runner: Some(runner),
            stdin,
            stop,
            id,
            ending: None,
            pkexec: false,
            spoke: false,
        })
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn answer(&mut self, text: &str) -> io::Result<()> {
        let mut object = Map::new();
        object.insert("kind".to_string(), Value::from("answer"));
        object.insert("text".to_string(), Value::from(text));
        write(&self.stdin, &Value::Object(object).to_string())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn ended(&self) -> bool {
        self.ending.is_some()
    }

    pub fn wait(&mut self, limit: Duration) -> Option<Event> {
        if self.ending.is_some() {
            return None;
        }
        match self.events.recv_timeout(limit) {
            Ok(event) => {
                self.spoke = true;
                Some(event)
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                let ending = match self.runner.take().map(JoinHandle::join) {
                    Some(Ok(ending)) => ending,
                    _ => Ending {
                        errors: "the run panicked".to_string(),
                        ..Ending::default()
                    },
                };
                self.ending = Some(ending);
                None
            }
        }
    }

    pub fn end(mut self) -> Ending {
        while self.ending.is_none() {
            self.wait(TICK);
        }
        self.ending.take().unwrap_or_default()
    }
}

impl Iterator for Events {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        loop {
            if let Some(event) = self.wait(TICK) {
                return Some(event);
            }
            if self.ending.is_some() {
                return None;
            }
        }
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        if self.ending.is_none() {
            self.stop.store(true, Ordering::SeqCst);
        }
    }
}
