use std::env;
use std::io::{self, IsTerminal, Stdout};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Duration;

use crossterm::event::{self, Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::awk;
use crate::events::{self, Ending, Event, Events, Kind as Said};
use crate::privilege::{self, Root};
use crate::status::Status;
use crate::words::t;

const LABEL: usize = 34;
const ACROSS: usize = 76;
const FAR: usize = 100;
const FEW: usize = 8;
const JUMP: usize = 10;
const TICK: Duration = Duration::from_millis(100);
const LINES: usize = 3;
const DAY: i32 = 24 * 60;
const BAR: u64 = 24;
const KEPT: usize = 5000;
const LEAVE: &[u8] = b"\x1b[?1049l\x1b[?25h";

static ACTIVE: AtomicBool = AtomicBool::new(false);
static SAVED: OnceLock<libc::termios> = OnceLock::new();

type Changed = Rc<dyn Fn(&str, &mut Screen)>;
type Pressed = Rc<dyn Fn(&mut Screen)>;
type Fill = Rc<dyn Fn() -> Vec<Row>>;

#[derive(Clone)]
enum Kind {
    Heading,
    Toggle,
    Choice(Vec<(String, String)>),
    Slider { min: f64, max: f64, step: f64 },
    Time,
    Text,
    Button,
    Note,
    Arrange(Vec<(String, String)>),
}

#[derive(Clone)]
pub struct Row {
    label: String,
    kind: Kind,
    value: String,
    help: String,
    words: String,
    unit: String,
    status: Option<Status>,
    changed: Option<Changed>,
}

pub struct Page {
    title: String,
    rows: Vec<Row>,
    fill: Option<Fill>,
    keys: Vec<(char, String, Pressed)>,
    every: Option<Duration>,
    cursor: usize,
    top: usize,
    filter: String,
    searching: bool,
    draft: Option<String>,
    line: usize,
    at: usize,
}

#[derive(Clone, Default)]
struct Notice {
    status: Option<Status>,
    text: String,
}

pub struct Screen {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    notice: Notice,
    depth: usize,
    kept: Option<libc::termios>,
}

enum Done {
    Stay,
    Leave,
    Call(Changed, String),
    Press(Pressed),
    Pick(usize),
    Add,
}

fn console() -> bool {
    env::var("TERM").is_ok_and(|term| term == "linux")
}

pub fn usable() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb")
}

impl Status {
    pub fn square(self) -> &'static str {
        match (self, console()) {
            (Status::Pass, false) => "■",
            (Status::Fail, false) => "▨",
            (Status::Warn, false) => "▧",
            (Status::Running, false) => "▩",
            (Status::NotRun, false) => "□",
            (Status::Pass, true) => "█",
            (Status::Fail, true) => "▓",
            (Status::Warn | Status::Running, true) => "▒",
            (Status::NotRun, true) => "░",
        }
    }

    pub fn caps(self) -> String {
        match self {
            Status::Pass => t("Pass", &[]).to_uppercase(),
            Status::Fail => t("Fail", &[]).to_uppercase(),
            Status::Warn => t("Warn", &[]).to_uppercase(),
            Status::Running => String::from("..."),
            Status::NotRun => String::from("--"),
        }
    }

    pub fn from_caps(word: &str) -> Option<Status> {
        match word {
            "PASS" => Some(Status::Pass),
            "FAIL" => Some(Status::Fail),
            "WARN" => Some(Status::Warn),
            "SKIP" | "--" => Some(Status::NotRun),
            _ => None,
        }
    }

    fn tag(self) -> String {
        let word = self.caps();
        let pad = 5usize.saturating_sub(word.chars().count());
        format!("{} {word}{}", self.square(), " ".repeat(pad))
    }
}

fn typed(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(letter)
            if !letter.is_control()
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(letter)
        }
        _ => None,
    }
}

fn control(key: &KeyEvent, letter: char) -> bool {
    key.code == KeyCode::Char(letter) && key.modifiers.contains(KeyModifiers::CONTROL)
}

fn found(text: &str, filter: &str) -> bool {
    let text = text.to_lowercase();
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

fn yes(on: bool) -> String {
    String::from(if on { "yes" } else { "no" })
}

fn minutes(text: &str) -> Option<i32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(hours) || hours.len() > 2 || minutes.len() != 2 || !digits(minutes) {
        return None;
    }
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

fn clock(minutes: i32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn quarter(text: &str, fallback: &str, direction: i32) -> String {
    let now = minutes(text)
        .or_else(|| minutes(fallback))
        .unwrap_or(7 * 60);
    let next = if direction > 0 {
        (now / 15 + 1) * 15
    } else {
        ((now + 14) / 15 - 1) * 15
    };
    clock(next.rem_euclid(DAY))
}

fn parts(value: &str) -> Vec<Vec<String>> {
    let mut found: Vec<Vec<String>> = value
        .split('|')
        .take(LINES)
        .map(|part| part.split_whitespace().map(String::from).collect())
        .collect();
    found.resize(LINES, Vec::new());
    found
}

fn joined(parts: &[Vec<String>]) -> String {
    parts
        .iter()
        .map(|part| part.join(" "))
        .collect::<Vec<_>>()
        .join("|")
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(value, label)| (value.to_string(), label.to_string()))
        .collect()
}

fn named<'a>(pairs: &'a [(String, String)], value: &'a str) -> &'a str {
    pairs
        .iter()
        .find(|(each, _)| each == value)
        .map_or(value, |(_, label)| label.as_str())
}

fn wide(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        Span::raw(text).width()
    }
}

fn pad(text: &str, room: usize) -> String {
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

fn cut(text: &str, room: usize) -> String {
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

fn columns(label: &str, value: &str, room: usize, last: bool) -> String {
    let left = room.saturating_sub(wide(value) + 1);
    let left = match last {
        true => left,
        false => left.min(wide(label)).max(LABEL.min(room / 2)),
    };
    let (label, value) = (cut(label, left), cut(value, room.saturating_sub(left + 1)));
    format!("{} {value}", pad(&label, left))
}

fn lit() -> (&'static str, &'static str) {
    if console() {
        ("█", "░")
    } else {
        ("■", "□")
    }
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let mut line = String::new();
        for word in raw.split(' ') {
            let room = wide(&line);
            if room > 0 && room + 1 + wide(word) > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            while wide(&line) > width {
                let first = line.chars().next().map_or(1, char::len_utf8);
                let rest = line.split_off(fitting(&line, width).max(first));
                lines.push(std::mem::replace(&mut line, rest));
            }
        }
        lines.push(line);
    }
    lines
}

fn dim(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::DIM))
}

fn bold(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::BOLD))
}

fn inverted(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::REVERSED))
}

fn bar(done: u64, total: u64) -> String {
    let filled = if total == 0 {
        0
    } else {
        done.min(total) * BAR / total
    };
    let (full, empty) = lit();
    let percent = if total == 0 {
        0
    } else {
        done.min(total) * 100 / total
    };
    format!(
        "{}{} {percent:>3}%",
        full.repeat(filled as usize),
        empty.repeat((BAR - filled) as usize)
    )
}

fn hints(pairs: &[String], width: usize) -> Line<'static> {
    let mut pairs = pairs.to_vec();
    while pairs.len() > 1 && wide(&pairs.join(" · ")) > width {
        pairs.remove(pairs.len() - 2);
    }
    Line::from(dim(pairs.join(" · ")))
}

impl Row {
    fn build(label: &str, kind: Kind, value: String) -> Row {
        Row {
            label: label.to_string(),
            kind,
            value,
            help: String::new(),
            words: label.to_lowercase(),
            unit: String::new(),
            status: None,
            changed: None,
        }
    }

    pub fn toggle(label: &str, on: bool) -> Row {
        Row::build(label, Kind::Toggle, yes(on))
    }

    pub fn choice(label: &str, choices: &[(&str, &str)], value: &str) -> Row {
        Row::build(label, Kind::Choice(owned(choices)), value.to_string())
    }

    pub fn slider(label: &str, min: f64, max: f64, step: f64, value: f64) -> Row {
        let step = if step > 0.0 { step } else { 1.0 };
        let max = if max > min { max } else { min + step };
        let mut row = Row::build(label, Kind::Slider { min, max, step }, String::new());
        row.value = awk::text(row.snapped(value));
        row
    }

    pub fn time(label: &str, value: &str) -> Row {
        Row::build(label, Kind::Time, value.to_string())
    }

    pub fn text(label: &str, value: &str) -> Row {
        Row::build(label, Kind::Text, value.to_string())
    }

    pub fn button(label: &str, press: &str) -> Row {
        Row::build(label, Kind::Button, press.to_string())
    }

    pub fn note(label: &str, detail: &str) -> Row {
        Row::build(label, Kind::Note, detail.to_string())
    }

    pub fn arrange(label: &str, value: &str, names: &[(&str, &str)]) -> Row {
        Row::build(label, Kind::Arrange(owned(names)), joined(&parts(value)))
    }

    pub fn help(mut self, text: &str) -> Row {
        self.help = text.to_string();
        self.words = format!("{} {}", self.words, text.to_lowercase());
        self
    }

    pub fn keywords(mut self, words: &[&str]) -> Row {
        for word in words {
            self.words.push(' ');
            self.words.push_str(&word.to_lowercase());
        }
        self
    }

    pub fn unit(mut self, unit: &str) -> Row {
        self.unit = unit.to_string();
        self
    }

    pub fn status(mut self, status: Option<Status>) -> Row {
        self.status = status;
        self
    }

    pub fn on_change(mut self, changed: impl Fn(&str, &mut Screen) + 'static) -> Row {
        self.changed = Some(Rc::new(changed));
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    fn snapped(&self, value: f64) -> f64 {
        let Kind::Slider { min, max, step } = self.kind else {
            return value;
        };
        let value = if value.is_finite() { value } else { min };
        let value = min + ((value - min) / step).round() * step;
        (value.clamp(min, max) * 100.0).round() / 100.0
    }

    fn selectable(&self) -> bool {
        !matches!(self.kind, Kind::Heading)
    }

    fn matches(&self, filter: &str) -> bool {
        self.selectable() && found(&self.words, filter)
    }

    fn name(&self) -> String {
        let tag = self.status.map(|status| format!("{} ", status.tag()));
        tag.unwrap_or_default() + &self.label
    }

    fn shown(&self) -> String {
        match &self.kind {
            Kind::Toggle if self.value == "yes" => format!("{} {}", lit().0, t("On", &[])),
            Kind::Toggle => format!("{} {}", lit().1, t("Off", &[])),
            Kind::Choice(choices) => format!("‹ {} ›", named(choices, &self.value)),
            Kind::Slider { min, max, .. } => {
                let reading = awk::text(awk::value(&self.value));
                let reading = match self.unit.as_str() {
                    "" => reading,
                    "%" => format!("{reading}%"),
                    unit => format!("{reading} {unit}"),
                };
                let span = (max - min).max(f64::EPSILON);
                let filled = ((awk::value(&self.value) - min) / span * 10.0)
                    .round()
                    .clamp(0.0, 10.0);
                let (full, empty) = lit();
                format!(
                    "{}{} {reading}",
                    full.repeat(filled as usize),
                    empty.repeat(10 - filled as usize)
                )
            }
            Kind::Button => format!("[ {} ]", self.value),
            Kind::Heading | Kind::Arrange(_) => String::new(),
            Kind::Time | Kind::Text if self.value.is_empty() => t("Not set", &[]),
            Kind::Time | Kind::Text | Kind::Note => self.value.clone(),
        }
    }

    fn told(&self, value: String) -> Done {
        match &self.changed {
            Some(changed) => Done::Call(Rc::clone(changed), value),
            None => Done::Stay,
        }
    }
}

impl Page {
    pub fn new(title: &str) -> Page {
        Page {
            title: title.to_string(),
            rows: Vec::new(),
            fill: None,
            keys: Vec::new(),
            every: None,
            cursor: 0,
            top: 0,
            filter: String::new(),
            searching: false,
            draft: None,
            line: 0,
            at: 0,
        }
    }

    pub fn row(mut self, row: Row) -> Page {
        self.rows.push(row);
        self
    }

    pub fn heading(self, text: &str) -> Page {
        self.row(Row::build(text, Kind::Heading, String::new()))
    }

    pub fn fill(mut self, rows: impl Fn() -> Vec<Row> + 'static) -> Page {
        self.fill = Some(Rc::new(rows));
        self
    }

    pub fn key(
        mut self,
        letter: char,
        does: &str,
        pressed: impl Fn(&mut Screen) + 'static,
    ) -> Page {
        self.keys.push((letter, does.to_string(), Rc::new(pressed)));
        self
    }

    pub fn every(mut self, every: Duration) -> Page {
        self.every = Some(every);
        self
    }

    fn refill(&mut self) {
        if let Some(fill) = &self.fill {
            self.rows = fill();
        }
        self.settle();
    }

    fn shown(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|at| self.filter.is_empty() || self.rows[*at].matches(&self.filter))
            .collect()
    }

    fn current(&self) -> Option<usize> {
        let shown = self.shown();
        shown
            .get(self.cursor)
            .copied()
            .filter(|at| self.rows[*at].selectable())
    }

    fn settle(&mut self) {
        let shown = self.shown();
        self.cursor = self.cursor.min(shown.len().saturating_sub(1));
        if self.current().is_none() && !self.step(1) {
            self.step(-1);
        }
    }

    fn step(&mut self, delta: isize) -> bool {
        let shown = self.shown();
        let mut at = self.cursor as isize + delta;
        while at >= 0 && (at as usize) < shown.len() {
            if self.rows[shown[at as usize]].selectable() {
                self.cursor = at as usize;
                self.line = if delta < 0 { LINES - 1 } else { 0 };
                self.at = 0;
                return true;
            }
            at += delta;
        }
        false
    }

    fn walk(&mut self, delta: isize, count: usize) {
        for _ in 0..count {
            if !self.step(delta) {
                break;
            }
        }
    }

    fn arranged(&self) -> Option<(usize, Vec<Vec<String>>)> {
        let at = self.current()?;
        matches!(self.rows[at].kind, Kind::Arrange(_)).then(|| (at, parts(&self.rows[at].value)))
    }

    fn press(&mut self, key: KeyEvent) -> Done {
        if self.draft.is_some() {
            return self.edit(key);
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if let Some((at, lines)) = self.arranged() {
            if let Some(done) = self.arrange(at, lines, key.code, shift) {
                return done;
            }
        }
        match key.code {
            KeyCode::Up | KeyCode::BackTab => self.walk(-1, 1),
            KeyCode::Down | KeyCode::Tab => self.walk(1, 1),
            KeyCode::PageUp => self.walk(-1, JUMP),
            KeyCode::PageDown => self.walk(1, JUMP),
            KeyCode::Home => self.walk(-1, self.rows.len()),
            KeyCode::End => self.walk(1, self.rows.len()),
            KeyCode::Esc if self.searching => self.search(false),
            KeyCode::Esc => return Done::Leave,
            _ if control(&key, 'c') => return Done::Leave,
            KeyCode::Backspace if self.filter.is_empty() => self.search(false),
            KeyCode::Backspace => {
                self.filter.pop();
                self.cursor = 0;
                self.settle();
            }
            KeyCode::Enter => return self.activate(),
            KeyCode::Char(' ') if !self.searching => return self.space(),
            KeyCode::Left => return self.across(-1),
            KeyCode::Right => return self.across(1),
            _ => {}
        }
        let Some(letter) = typed(&key) else {
            return Done::Stay;
        };
        if !self.searching && letter == '/' {
            self.search(true);
        } else if self.searching || self.keys.is_empty() {
            self.searching = true;
            self.filter.push(letter);
            self.cursor = 0;
            self.settle();
        } else if let Some((_, _, pressed)) = self.keys.iter().find(|(each, _, _)| *each == letter)
        {
            return Done::Press(Rc::clone(pressed));
        }
        Done::Stay
    }

    fn search(&mut self, on: bool) {
        self.searching = on;
        if !self.filter.is_empty() {
            self.filter.clear();
            self.cursor = 0;
            self.settle();
        }
    }

    fn activate(&mut self) -> Done {
        let Some(at) = self.current() else {
            return Done::Stay;
        };
        let row = &self.rows[at];
        match &row.kind {
            Kind::Toggle => self.flip(at),
            Kind::Choice(_) => Done::Pick(at),
            Kind::Time | Kind::Text => {
                self.draft = Some(row.value.clone());
                Done::Stay
            }
            Kind::Button => row.told(row.value.clone()),
            _ => Done::Stay,
        }
    }

    fn space(&mut self) -> Done {
        let Some(at) = self.current() else {
            return Done::Stay;
        };
        match &self.rows[at].kind {
            Kind::Toggle => self.flip(at),
            Kind::Button => self.rows[at].told(self.rows[at].value.clone()),
            Kind::Choice(_) => self.across(1),
            _ => Done::Stay,
        }
    }

    fn flip(&mut self, at: usize) -> Done {
        let row = &mut self.rows[at];
        row.value = yes(row.value != "yes");
        row.told(row.value.clone())
    }

    fn across(&mut self, direction: i32) -> Done {
        let Some(at) = self.current() else {
            return Done::Stay;
        };
        let row = &mut self.rows[at];
        match &row.kind {
            Kind::Choice(choices) if !choices.is_empty() => {
                let count = choices.len() as i32;
                let next = match choices.iter().position(|(value, _)| *value == row.value) {
                    Some(now) => (now as i32 + direction).rem_euclid(count),
                    None => 0,
                };
                row.value = choices[next as usize].0.clone();
            }
            Kind::Slider { step, .. } => {
                let next = row.snapped(awk::value(&row.value) + f64::from(direction) * step);
                let next = awk::text(next);
                if next == row.value {
                    return Done::Stay;
                }
                row.value = next;
            }
            _ => return Done::Stay,
        }
        row.told(row.value.clone())
    }

    fn edit(&mut self, key: KeyEvent) -> Done {
        let Some(at) = self.current() else {
            self.draft = None;
            return Done::Stay;
        };
        let time = matches!(self.rows[at].kind, Kind::Time);
        let Some(draft) = self.draft.as_mut() else {
            return Done::Stay;
        };
        match key.code {
            KeyCode::Esc => self.draft = None,
            KeyCode::Enter => {
                let text = self.draft.take().unwrap_or_default();
                let row = &mut self.rows[at];
                let value = if time {
                    match minutes(&text) {
                        Some(minutes) => clock(minutes),
                        None => return Done::Stay,
                    }
                } else {
                    text
                };
                if value == row.value {
                    return Done::Stay;
                }
                row.value = value;
                return row.told(row.value.clone());
            }
            KeyCode::Backspace => {
                draft.pop();
            }
            KeyCode::Up | KeyCode::Down if time => {
                let direction = if key.code == KeyCode::Up { 1 } else { -1 };
                *draft = quarter(draft, &self.rows[at].value, direction);
            }
            _ if control(&key, 'u') => draft.clear(),
            _ => {
                let fits = |letter: &char| {
                    !time || ((letter.is_ascii_digit() || *letter == ':') && draft.len() < 5)
                };
                if let Some(letter) = typed(&key).filter(fits) {
                    draft.push(letter);
                }
            }
        }
        Done::Stay
    }

    fn arrange(
        &mut self,
        at: usize,
        mut lines: Vec<Vec<String>>,
        code: KeyCode,
        shift: bool,
    ) -> Option<Done> {
        self.line = self.line.min(LINES - 1);
        self.at = self.at.min(lines[self.line].len());
        let adding = self.at == lines[self.line].len();
        let save = |page: &mut Page, lines: &[Vec<String>]| {
            let row = &mut page.rows[at];
            row.value = joined(lines);
            row.told(row.value.clone())
        };
        match code {
            KeyCode::Delete if !adding => {
                lines[self.line].remove(self.at);
                Some(save(self, &lines))
            }
            KeyCode::Left | KeyCode::Right if shift && !adding => {
                let to = if code == KeyCode::Left {
                    self.at.checked_sub(1)?
                } else {
                    self.at + 1
                };
                if to >= lines[self.line].len() {
                    return Some(Done::Stay);
                }
                lines[self.line].swap(self.at, to);
                self.at = to;
                Some(save(self, &lines))
            }
            KeyCode::Up | KeyCode::Down if shift && !adding => {
                let to = if code == KeyCode::Up {
                    self.line.checked_sub(1)?
                } else {
                    self.line + 1
                };
                if to >= LINES {
                    return Some(Done::Stay);
                }
                let name = lines[self.line].remove(self.at);
                let place = self.at.min(lines[to].len());
                lines[to].insert(place, name);
                self.line = to;
                self.at = place;
                Some(save(self, &lines))
            }
            KeyCode::Left | KeyCode::Right => {
                let count = lines[self.line].len() as isize + 1;
                let direction = if code == KeyCode::Left { -1 } else { 1 };
                self.at = (self.at as isize + direction).rem_euclid(count) as usize;
                Some(Done::Stay)
            }
            KeyCode::Up if self.line > 0 => {
                self.line -= 1;
                self.at = self.at.min(lines[self.line].len());
                Some(Done::Stay)
            }
            KeyCode::Down if self.line + 1 < LINES => {
                self.line += 1;
                self.at = self.at.min(lines[self.line].len());
                Some(Done::Stay)
            }
            KeyCode::Enter if adding => Some(Done::Add),
            _ => None,
        }
    }

    fn added(&mut self, at: usize, name: &str) -> Done {
        let mut lines = parts(&self.rows[at].value);
        let line = self.line.min(LINES - 1);
        lines[line].push(name.to_string());
        self.at = lines[line].len() - 1;
        let row = &mut self.rows[at];
        row.value = joined(&lines);
        row.told(row.value.clone())
    }

    fn edge(&self) -> usize {
        let buttons = self.rows.iter();
        let buttons = buttons.filter(|row| matches!(row.kind, Kind::Button));
        let long = buttons.map(|row| wide(&row.name()) + 1 + wide(&row.shown()));
        long.max().unwrap_or(0).clamp(ACROSS, FAR)
    }

    fn lines(&self, at: usize, focused: bool, width: usize, edge: usize) -> Vec<Line<'static>> {
        let row = &self.rows[at];
        if let Kind::Heading = row.kind {
            return vec![Line::from(bold(cut(&row.label, width)))];
        }
        let value = match (&self.draft, focused) {
            (Some(draft), true) => tail(&format!("{draft}_"), width.saturating_sub(3) / 2),
            _ => row.shown(),
        };
        let label = row.name();
        let room = width.saturating_sub(3);
        let text = match &row.kind {
            _ if value.is_empty() => cut(&label, room),
            Kind::Button => columns(&label, &value, room.min(edge), true),
            _ => columns(&label, &value, room, false),
        };
        let flip = focused || row.status == Some(Status::Fail);
        let first = match (focused, flip) {
            (true, _) => Line::from(vec![
                Span::raw(">"),
                inverted(format!(" {} ", pad(&text, room))),
            ]),
            (false, true) => Line::from(vec![Span::raw("  "), inverted(text)]),
            _ => Line::from(format!("  {text}")),
        };
        let mut lines = vec![first];
        if let Kind::Arrange(names) = &row.kind {
            let sides = [t("Left", &[]), t("Middle", &[]), t("Right", &[])];
            for (line, (side, items)) in sides.iter().zip(parts(&row.value)).enumerate() {
                let mut spans = vec![dim(format!("      {} ", pad(side, 8)))];
                for (spot, name) in items.iter().enumerate() {
                    let label = format!(" {} ", named(names, name));
                    if focused && line == self.line && spot == self.at {
                        spans.push(inverted(label));
                    } else {
                        spans.push(Span::raw(label));
                    }
                }
                let add = String::from(" + ");
                if focused && line == self.line && self.at >= items.len() {
                    spans.push(inverted(add));
                } else {
                    spans.push(dim(add));
                }
                lines.push(Line::from(spans));
            }
        }
        lines
    }

    fn keys(&self, deep: bool) -> Vec<String> {
        let pair = |keys: &str, word: &str| format!("{keys} {}", t(word, &[]));
        if self.draft.is_some() {
            let time = self
                .current()
                .is_some_and(|at| matches!(self.rows[at].kind, Kind::Time));
            let mut keys = vec![pair("Enter", "save"), pair("Esc", "cancel")];
            if time {
                keys.insert(0, pair("Up Down", "15 minutes"));
            }
            return keys;
        }
        let mut keys = match self.current().map(|at| &self.rows[at]) {
            Some(row) => match &row.kind {
                Kind::Toggle if self.searching => vec![pair("Enter", "flip")],
                Kind::Toggle => vec![pair("Space", "flip")],
                Kind::Choice(_) => vec![pair("Left Right", "change"), pair("Enter", "choose")],
                Kind::Slider { .. } => vec![pair("Left Right", "change")],
                Kind::Time | Kind::Text => vec![pair("Enter", "edit")],
                Kind::Button => vec![format!("Enter {}", row.value.to_lowercase())],
                Kind::Arrange(_)
                    if self.at >= parts(&row.value)[self.line.min(LINES - 1)].len() =>
                {
                    vec![pair("Left Right", "move"), pair("Enter", "add one")]
                }
                Kind::Arrange(_) => vec![
                    pair("Left Right", "move"),
                    pair("Shift Arrows", "move it"),
                    pair("Delete", "take it off"),
                ],
                Kind::Heading | Kind::Note => Vec::new(),
            },
            None => Vec::new(),
        };
        if !self.searching {
            keys.extend(
                self.keys
                    .iter()
                    .map(|(letter, does, _)| format!("{letter} {does}")),
            );
            keys.push(pair("/", "search"));
        }
        keys.push(match (self.searching, deep) {
            (true, _) => pair("Esc", "clear"),
            (false, true) => pair("Esc", "go back"),
            (false, false) => pair("Esc", "close"),
        });
        keys
    }

    fn draw(
        &mut self,
        area: ratatui::layout::Rect,
        notice: &Notice,
        deep: bool,
    ) -> Vec<Line<'static>> {
        let width = area.width as usize;
        let height = area.height as usize;
        let shown = self.shown();
        let current = self.current();
        let help = current.map_or("", |at| self.rows[at].help.as_str());
        let mut foot = notice.lines(width);
        foot.extend(
            few(help, width, 2)
                .into_iter()
                .map(|line| Line::from(dim(line))),
        );
        let room = height.saturating_sub(3 + foot.len()).max(1);
        let spans: Vec<usize> = shown
            .iter()
            .map(|at| match self.rows[*at].kind {
                Kind::Arrange(_) => 1 + LINES,
                _ => 1,
            })
            .collect();
        if spans.is_empty() {
            self.top = 0;
        } else {
            let cursor = self.cursor.min(spans.len() - 1);
            self.top = self.top.min(cursor);
            while self.top < cursor && spans[self.top..=cursor].iter().sum::<usize>() > room {
                self.top += 1;
            }
            while self.top > 0 && spans[self.top - 1..].iter().sum::<usize>() <= room {
                self.top -= 1;
            }
        }
        let mut title = vec![bold(cut(&self.title, width))];
        if self.searching {
            title.push(dim(format!("  ·  {} {}_", t("Search:", &[]), self.filter)));
        }
        let mut lines = vec![Line::from(title), Line::default()];
        let mut used = 0;
        let edge = self.edge();
        for (index, at) in shown.iter().enumerate().skip(self.top) {
            let focused = Some(*at) == current && index == self.cursor;
            for line in self.lines(*at, focused, width, edge) {
                if used < room {
                    lines.push(line);
                    used += 1;
                }
            }
        }
        if shown.is_empty() {
            let none = match self.filter.is_empty() {
                true => t("There's nothing here yet", &[]),
                false => t("Nothing matches %s", &[&self.filter]),
            };
            lines.push(Line::from(dim(format!("  {none}"))));
            used += 1;
        }
        lines.extend((used..room).map(|_| Line::default()));
        lines.extend(foot);
        lines.push(hints(&self.keys(deep), width));
        lines
    }
}

fn few(text: &str, width: usize, most: usize) -> Vec<String> {
    let mut lines = wrapped(text, width);
    if lines.len() > most {
        let rest = lines.split_off(most - 1).join(" ");
        lines.push(cut(&rest, width));
    }
    lines
}

impl Notice {
    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        if self.text.is_empty() {
            return Vec::new();
        }
        let tag = self
            .status
            .map(|status| format!("{} ", status.tag()))
            .unwrap_or_default();
        let indent = wide(&tag);
        let room = width.saturating_sub(indent);
        let lines = few(&self.text, room, 3).into_iter().enumerate();
        lines
            .map(|(at, line)| {
                let line = match at {
                    0 => format!("{tag}{line}"),
                    _ => format!("{}{line}", " ".repeat(indent)),
                };
                match self.status {
                    Some(Status::Fail) => Line::from(inverted(pad(&line, width))),
                    _ => Line::from(line),
                }
            })
            .collect()
    }
}

fn restore() {
    let _ = terminal::disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
}

extern "C" fn ended(signal: libc::c_int) {
    if ACTIVE.load(Ordering::SeqCst) {
        if let Some(saved) = SAVED.get() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, saved) };
        }
        unsafe { libc::write(libc::STDOUT_FILENO, LEAVE.as_ptr().cast(), LEAVE.len()) };
    }
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

fn settings() -> Option<libc::termios> {
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    (unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut saved) } == 0).then_some(saved)
}

fn guarded() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        if let Some(saved) = settings() {
            let _ = SAVED.set(saved);
        }
        let handler = ended as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
            unsafe { libc::signal(signal, handler) };
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            before(info);
        }));
    });
}

fn quiet<T>(work: impl FnOnce() -> T) -> T {
    let interrupt = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    let quit = unsafe { libc::signal(libc::SIGQUIT, libc::SIG_IGN) };
    let done = work();
    unsafe {
        libc::signal(libc::SIGINT, interrupt);
        libc::signal(libc::SIGQUIT, quit);
    }
    done
}

pub fn run(page: Page) -> io::Result<()> {
    let mut screen = Screen::start()?;
    screen.open(page)
}

struct Following {
    steps: Vec<(Option<Status>, String)>,
    progress: Option<(String, u64, u64)>,
    log: Vec<String>,
}

impl Following {
    fn finish(&mut self, status: Status) {
        if let Some(step) = self
            .steps
            .iter_mut()
            .rev()
            .find(|(mark, _)| *mark == Some(Status::Running))
        {
            step.0 = Some(status);
        }
    }

    fn heard(&mut self, event: &Event) {
        let text = event.text.clone();
        match event.kind {
            Said::Busy => {
                self.finish(Status::Pass);
                self.progress = None;
                self.steps.push((Some(Status::Running), text));
            }
            Said::Done => self.finish(Status::Pass),
            Said::Ok => {
                self.finish(Status::Pass);
                self.steps.push((Some(Status::Pass), text));
            }
            Said::Warn => {
                self.finish(Status::Warn);
                self.steps.push((Some(Status::Warn), text));
            }
            Said::Fail => {
                self.finish(Status::Fail);
                self.steps.push((Some(Status::Fail), text));
            }
            Said::Skip => {
                self.finish(Status::NotRun);
                self.steps.push((Some(Status::NotRun), text));
            }
            Said::Rule => self.steps.push((None, text)),
            Said::Result => {
                let status = event.items.last().and_then(|word| Status::from_caps(word));
                self.steps.push((status, text));
            }
            Said::Progress => self.progress = Some((text, event.done, event.total)),
            Said::Text | Said::Note | Said::Log => {
                self.log.extend(text.lines().map(String::from));
                let extra = self.log.len().saturating_sub(KEPT);
                self.log.drain(..extra);
            }
            Said::Choose | Said::Input | Said::Password => {}
        }
    }

    fn lines(
        &self,
        title: &str,
        width: usize,
        height: usize,
        keys: &[String],
    ) -> Vec<Line<'static>> {
        let mut lines = vec![Line::from(bold(cut(title, width))), Line::default()];
        let mut steps: Vec<Line<'static>> = self
            .steps
            .iter()
            .map(|(status, text)| match status {
                Some(Status::Fail) => Line::from(vec![
                    Span::raw("  "),
                    inverted(cut(
                        &format!("{} {text}", Status::Fail.tag()),
                        width.saturating_sub(2),
                    )),
                ]),
                Some(status) => Line::from(format!(
                    "  {}",
                    cut(&format!("{} {text}", status.tag()), width.saturating_sub(2))
                )),
                None => Line::from(bold(cut(text, width))),
            })
            .collect();
        let mut below: Vec<Line<'static>> = Vec::new();
        if let Some((text, done, total)) = &self.progress {
            below.push(Line::default());
            below.push(Line::from(format!(
                "  {}",
                cut(text, width.saturating_sub(2))
            )));
            below.push(Line::from(format!("  {}", bar(*done, *total))));
        }
        let room = height.saturating_sub(lines.len() + below.len() + 3);
        let log_room = room.saturating_sub(steps.len()).min(6);
        let step_room = room.saturating_sub(log_room);
        let skip = steps.len().saturating_sub(step_room);
        lines.extend(steps.drain(skip..));
        lines.extend(below);
        if log_room > 1 && !self.log.is_empty() {
            lines.push(Line::default());
            let start = self.log.len().saturating_sub(log_room - 1);
            for line in &self.log[start..] {
                lines.push(Line::from(dim(format!(
                    "  {}",
                    cut(line, width.saturating_sub(2))
                ))));
            }
        }
        let filled = height.saturating_sub(1);
        lines.truncate(filled);
        lines.extend((lines.len()..filled).map(|_| Line::default()));
        lines.push(hints(keys, width));
        lines
    }
}

impl Screen {
    pub fn start() -> io::Result<Screen> {
        guarded();
        terminal::enable_raw_mode()?;
        ACTIVE.store(true, Ordering::SeqCst);
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen, cursor::Hide) {
            restore();
            return Err(error);
        }
        let mut terminal = match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => terminal,
            Err(error) => {
                restore();
                return Err(error);
            }
        };
        let _ = terminal.clear();
        Ok(Screen {
            terminal,
            notice: Notice::default(),
            depth: 0,
            kept: None,
        })
    }

    fn paint(
        &mut self,
        lines: impl FnOnce(ratatui::layout::Rect) -> Vec<Line<'static>>,
    ) -> io::Result<()> {
        self.terminal.draw(|frame| {
            let area = frame.area();
            let mut lines = lines(area);
            for span in lines.iter_mut().flat_map(|line| line.spans.iter_mut()) {
                if span.content.chars().any(char::is_control) {
                    span.content = events::clean(&span.content).into_owned().into();
                }
            }
            frame.render_widget(Paragraph::new(lines), area);
        })?;
        Ok(())
    }

    fn key(&mut self, wait: Option<Duration>) -> io::Result<Option<KeyEvent>> {
        if let Some(wait) = wait {
            if !event::poll(wait)? {
                return Ok(None);
            }
        }
        match event::read()? {
            Input::Key(key) if key.kind != KeyEventKind::Release => Ok(Some(key)),
            _ => Ok(None),
        }
    }

    pub fn notice(&mut self, text: &str) {
        self.notice = Notice {
            status: None,
            text: text.to_string(),
        };
    }

    pub fn told(&mut self, status: Status, text: &str) {
        self.notice = Notice {
            status: Some(status),
            text: text.to_string(),
        };
    }

    pub fn open(&mut self, page: Page) -> io::Result<()> {
        self.depth += 1;
        let opened = self.opened(page);
        self.depth -= 1;
        opened
    }

    fn opened(&mut self, mut page: Page) -> io::Result<()> {
        page.refill();
        loop {
            let notice = self.notice.clone();
            let deep = self.depth > 1;
            self.paint(|area| page.draw(area, &notice, deep))?;
            let Some(key) = self.key(page.every)? else {
                if page.every.is_some() && page.draft.is_none() {
                    page.refill();
                }
                continue;
            };
            let done = page.press(key);
            if !matches!(done, Done::Stay) {
                self.notice = Notice::default();
            }
            match done {
                Done::Stay => {}
                Done::Leave => return Ok(()),
                Done::Call(changed, value) => {
                    changed(&value, self);
                    page.refill();
                }
                Done::Press(pressed) => {
                    pressed(self);
                    page.refill();
                }
                Done::Pick(at) => {
                    let Kind::Choice(choices) = page.rows[at].kind.clone() else {
                        continue;
                    };
                    let labels: Vec<&str> =
                        choices.iter().map(|(_, label)| label.as_str()).collect();
                    let title = page.rows[at].label.clone();
                    if let Some(label) = self.choose(&title, &[], &labels)? {
                        if let Some((value, _)) = choices.iter().find(|(_, each)| *each == label) {
                            let row = &mut page.rows[at];
                            if row.value != *value {
                                row.value = value.clone();
                                if let Done::Call(changed, value) = row.told(value.clone()) {
                                    changed(&value, self);
                                    page.refill();
                                }
                            }
                        }
                    }
                }
                Done::Add => {
                    let Some(at) = page.current() else {
                        continue;
                    };
                    let Kind::Arrange(names) = page.rows[at].kind.clone() else {
                        continue;
                    };
                    let placed = parts(&page.rows[at].value).concat();
                    let free: Vec<&(String, String)> = names
                        .iter()
                        .filter(|(name, _)| !placed.contains(name))
                        .collect();
                    if free.is_empty() {
                        self.notice(&t("Every one is placed already", &[]));
                        continue;
                    }
                    let labels: Vec<&str> = free.iter().map(|(_, label)| label.as_str()).collect();
                    let title = page.rows[at].label.clone();
                    if let Some(label) = self.choose(&title, &[], &labels)? {
                        if let Some((name, _)) = free.iter().find(|(_, each)| *each == label) {
                            if let Done::Call(changed, value) = page.added(at, name) {
                                changed(&value, self);
                                page.refill();
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn choose(
        &mut self,
        title: &str,
        lines: &[&str],
        items: &[&str],
    ) -> io::Result<Option<String>> {
        let back = t("Go back", &[]);
        let mut filter = String::new();
        let mut cursor = 0usize;
        let mut top = 0usize;
        loop {
            let mut all = vec![back.as_str()];
            all.extend(items.iter().copied().filter(|item| found(item, &filter)));
            cursor = cursor.min(all.len() - 1);
            let mut keys = vec![
                format!("Up Down {}", t("move", &[])),
                format!("Enter {}", t("choose", &[])),
            ];
            if items.len() >= FEW {
                keys.push(t("Type to search", &[]));
            }
            keys.push(match filter.is_empty() {
                true => format!("Esc {}", t("go back", &[])),
                false => format!("Esc {}", t("clear", &[])),
            });
            self.paint(|area| {
                let width = area.width as usize;
                let height = area.height as usize;
                let mut head = vec![bold(cut(title, width))];
                if !filter.is_empty() {
                    head.push(dim(format!("  ·  {} {filter}", t("Search:", &[]))));
                }
                let mut shown = vec![Line::from(head), Line::default()];
                for line in lines {
                    shown.extend(wrapped(line, width).into_iter().map(Line::from));
                }
                if !lines.is_empty() {
                    shown.push(Line::default());
                }
                shown.truncate(height.saturating_sub(1 + all.len().min(3)).max(1));
                let room = height.saturating_sub(shown.len() + 1).max(1);
                top = top.min(cursor).max((cursor + 1).saturating_sub(room));
                for (at, item) in all.iter().enumerate().skip(top).take(room) {
                    let across = width.saturating_sub(3);
                    let item = cut(item, across);
                    shown.push(if at == cursor {
                        let item = pad(&item, across);
                        Line::from(vec![Span::raw(">"), inverted(format!(" {item} "))])
                    } else {
                        Line::from(format!("  {item}"))
                    });
                }
                shown.truncate(height.saturating_sub(1));
                shown.extend((shown.len()..height.saturating_sub(1)).map(|_| Line::default()));
                shown.push(hints(&keys, width));
                shown
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Up | KeyCode::BackTab => cursor = cursor.saturating_sub(1),
                KeyCode::Down | KeyCode::Tab => cursor = (cursor + 1).min(all.len() - 1),
                KeyCode::PageUp => cursor = cursor.saturating_sub(JUMP),
                KeyCode::PageDown => cursor = (cursor + JUMP).min(all.len() - 1),
                KeyCode::Home => cursor = 0,
                KeyCode::End => cursor = all.len() - 1,
                KeyCode::Esc if !filter.is_empty() => {
                    filter.clear();
                    cursor = 0;
                }
                KeyCode::Esc => return Ok(None),
                _ if control(&key, 'c') => return Ok(None),
                KeyCode::Backspace if !filter.is_empty() => {
                    filter.pop();
                    cursor = 0;
                }
                KeyCode::Enter if cursor == 0 => return Ok(None),
                KeyCode::Enter => return Ok(Some(all[cursor].to_string())),
                _ if items.len() < FEW => {}
                _ => {
                    if let Some(letter) = typed(&key) {
                        filter.push(letter);
                        let left = items.iter().filter(|item| found(item, &filter)).count();
                        cursor = usize::from(left > 0);
                    }
                }
            }
        }
    }

    pub fn confirm(&mut self, title: &str, lines: &[&str], yes: &str) -> io::Result<bool> {
        Ok(self.choose(title, lines, &[yes])?.as_deref() == Some(yes))
    }

    fn field(
        &mut self,
        title: &str,
        above: &[&str],
        value: &str,
        enter: &str,
        secret: bool,
    ) -> io::Result<Option<String>> {
        let mut text = value.to_string();
        loop {
            let keys = vec![
                format!("Enter {enter}"),
                format!("Esc {}", t("go back", &[])),
            ];
            let shown = if secret {
                "*".repeat(text.chars().count())
            } else {
                text.clone()
            };
            self.paint(|area| {
                let width = area.width as usize;
                let height = area.height as usize;
                let mut lines: Vec<Line> = wrapped(title, width)
                    .into_iter()
                    .map(|line| Line::from(bold(line)))
                    .collect();
                lines.push(Line::default());
                for line in above {
                    lines.extend(wrapped(line, width).into_iter().map(Line::from));
                }
                if !above.is_empty() {
                    lines.push(Line::default());
                }
                lines.truncate(height.saturating_sub(2));
                lines.push(Line::from(format!(
                    "  {}_",
                    tail(&shown, width.saturating_sub(4))
                )));
                lines.extend((lines.len()..height.saturating_sub(1)).map(|_| Line::default()));
                lines.push(hints(&keys, width));
                lines
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Esc => return Ok(None),
                _ if control(&key, 'c') => return Ok(None),
                KeyCode::Enter => return Ok(Some(text)),
                KeyCode::Backspace => {
                    text.pop();
                }
                _ if control(&key, 'u') => text.clear(),
                _ => text.extend(typed(&key)),
            }
        }
    }

    pub fn input(&mut self, title: &str, value: &str) -> io::Result<Option<String>> {
        self.input_as(title, &[], value, &t("go on", &[]))
    }

    pub fn input_as(
        &mut self,
        title: &str,
        lines: &[&str],
        value: &str,
        enter: &str,
    ) -> io::Result<Option<String>> {
        self.field(title, lines, value, enter, false)
    }

    pub fn password(&mut self, title: &str) -> io::Result<Option<String>> {
        self.field(title, &[], "", &t("go on", &[]), true)
    }

    pub fn view(&mut self, title: &str, lines: &[String]) -> io::Result<()> {
        let mut top = 0usize;
        loop {
            let size = self.terminal.size()?;
            let width = size.width as usize;
            let room = (size.height as usize).saturating_sub(3).max(1);
            let all: Vec<String> = lines.iter().flat_map(|line| wrapped(line, width)).collect();
            let last = all.len().saturating_sub(room);
            top = top.min(last);
            let keys = vec![
                format!("Up Down {}", t("scroll", &[])),
                format!("Esc {}", t("go back", &[])),
            ];
            self.paint(|_| {
                let mut shown = vec![Line::from(bold(cut(title, width))), Line::default()];
                shown.extend(
                    all[top..(top + room).min(all.len())]
                        .iter()
                        .cloned()
                        .map(Line::from),
                );
                shown.extend((shown.len()..room + 2).map(|_| Line::default()));
                shown.push(hints(&keys, width));
                shown
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Up => top = top.saturating_sub(1),
                KeyCode::Down => top = (top + 1).min(last),
                KeyCode::PageUp => top = top.saturating_sub(room),
                KeyCode::PageDown | KeyCode::Char(' ') => top = (top + room).min(last),
                KeyCode::Home => top = 0,
                KeyCode::End => top = last,
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                _ => {}
            }
        }
    }

    fn suspend(&mut self) -> io::Result<()> {
        terminal::disable_raw_mode()?;
        self.kept = settings();
        execute!(io::stdout(), LeaveAlternateScreen, cursor::Show)
    }

    fn resume(&mut self) -> io::Result<()> {
        if let Some(kept) = self.kept.take() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &kept) };
        }
        terminal::enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, cursor::Hide)?;
        self.terminal.clear()
    }

    pub fn hand(&mut self, command: &mut Command) -> io::Result<ExitStatus> {
        self.suspend()?;
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
                Ok(())
            });
        }
        let status = quiet(|| command.status());
        self.resume()?;
        status
    }

    fn waiting(&mut self) -> io::Result<()> {
        self.suspend()?;
        println!("\n{}\n", t("Waiting for an administrator's password", &[]));
        Ok(())
    }

    fn first(&mut self, events: &mut Events) -> io::Result<Option<Event>> {
        let first = quiet(|| {
            loop {
                if let Some(event) = events.wait(TICK) {
                    return Some(event);
                }
                if events.ended() {
                    return None;
                }
            }
        });
        self.resume()?;
        Ok(first)
    }

    pub fn follow(&mut self, title: &str, mut events: Events) -> io::Result<Ending> {
        let mut first = None;
        if events.pkexec && !events.spoke {
            self.waiting()?;
            first = self.first(&mut events)?;
        }
        self.followed(title, events, first)
    }

    pub fn follow_root(&mut self, title: &str, root: Root) -> io::Result<Ending> {
        if !privilege::pkexec() {
            let events = root.run()?;
            return self.follow(title, events);
        }
        self.waiting()?;
        let mut events = match root.run() {
            Ok(events) => events,
            Err(error) => {
                self.resume()?;
                return Err(error);
            }
        };
        let first = self.first(&mut events)?;
        self.followed(title, events, first)
    }

    fn followed(
        &mut self,
        title: &str,
        mut events: Events,
        mut first: Option<Event>,
    ) -> io::Result<Ending> {
        let mut seen = Following {
            steps: Vec::new(),
            progress: None,
            log: Vec::new(),
        };
        let mut stopping = false;
        loop {
            let event = match first.take() {
                Some(event) => Some(event),
                None => events.wait(TICK),
            };
            if let Some(event) = event {
                if event.kind.asks() {
                    let given = match event.kind {
                        Said::Choose => {
                            let items: Vec<&str> = event.items.iter().map(String::as_str).collect();
                            self.choose(&event.text, &[], &items)?
                        }
                        Said::Password => self.password(&event.text)?,
                        _ => self.input(&event.text, "")?,
                    };
                    match given {
                        Some(text) => {
                            let _ = events.answer(&text);
                        }
                        None => {
                            stopping = true;
                            events.stop();
                        }
                    }
                } else {
                    seen.heard(&event);
                }
                continue;
            }
            if events.ended() {
                break;
            }
            let keys = vec![
                format!("Esc {}", t("stop", &[])),
                format!("L {}", t("show the log", &[])),
            ];
            self.paint(|area| seen.lines(title, area.width as usize, area.height as usize, &keys))?;
            if let Some(key) = self.key(Some(Duration::ZERO))? {
                match key.code {
                    KeyCode::Esc if !stopping => {
                        let stop = t("Stop", &[]);
                        if self.confirm(&t("Stop it?", &[]), &[], &stop)? {
                            stopping = true;
                            events.stop();
                        }
                    }
                    KeyCode::Char('l' | 'L') => self.view(title, &seen.log)?,
                    _ => {}
                }
            }
        }
        let ending = events.end();
        let failed = seen
            .steps
            .iter()
            .any(|(status, _)| *status == Some(Status::Fail));
        if ending.ok() {
            seen.finish(Status::Pass);
        } else {
            seen.finish(Status::Fail);
            if !failed {
                seen.steps.push((Some(Status::Fail), ending.to_string()));
            }
        }
        if !ending.errors.is_empty() {
            seen.log.extend(ending.errors.lines().map(String::from));
        }
        loop {
            let keys = vec![
                format!("Enter {}", t("close", &[])),
                format!("L {}", t("show the log", &[])),
            ];
            self.paint(|area| seen.lines(title, area.width as usize, area.height as usize, &keys))?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Enter | KeyCode::Esc => return Ok(ending),
                KeyCode::Char('l' | 'L') => self.view(title, &seen.log)?,
                _ => {}
            }
        }
    }
}

fn tail(text: &str, room: usize) -> String {
    let mut over = (wide(text) + 1).saturating_sub(room);
    if over <= 1 || room < 2 {
        return text.to_string();
    }
    let kept = text.char_indices().find(|(_, letter)| {
        let past = over == 0;
        over = over.saturating_sub(wide(letter.encode_utf8(&mut [0; 4])));
        past
    });
    format!("…{}", kept.map_or("", |(at, _)| &text[at..]))
}

impl Drop for Screen {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
        restore();
    }
}
