use std::env;
use std::io::{self, IsTerminal, Stdout};
use std::ops::Range;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::awk;
use crate::events::{self, Ending, Event, Events, Kind as Said};
use crate::print::{bar, squares};
use crate::privilege::{self, DISMISSED, NOT_ALLOWED, Root};
use crate::status::{Status, console};
use crate::text::{begins, cut, pad, wide, wrapped};
use crate::words::t;

const PAGE: usize = 90;
const TEXT: usize = 77;
const EDGE: usize = 2;
const GAP: usize = 2;
const APART: usize = 3;
pub const MARKS: usize = 11;
const AIR: usize = 2;
const FEW: usize = 8;
const ABOVE: usize = 6;
const FRAME: usize = 4;
const JUMP: usize = 10;
const LOW: usize = 10;
const ROOMY: usize = 18;
const TICK: Duration = Duration::from_millis(100);
const BEAT: Duration = Duration::from_millis(400);
const LINES: usize = 3;
const MOVES: &str = "Up Down";
const DAY: i32 = 24 * 60;
const KEPT: usize = 5000;
const PLAIN: [(&str, &str); 7] = [
    ("…", "."),
    ("‹", "<"),
    ("›", ">"),
    ("’", "'"),
    ("“", "\""),
    ("”", "\""),
    ("→", ">"),
];
const LEAVE: &[u8] = b"\x1b[?1049l\x1b[?25h";
const WIPE: &[u8] = b"\x1b[H\x1b[J";

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BARE: AtomicBool = AtomicBool::new(false);
static SAVED: OnceLock<libc::termios> = OnceLock::new();

type Changed = Rc<dyn Fn(&str, &mut Screen)>;
type Pressed = Rc<dyn Fn(&mut Screen)>;
type Fill = Rc<dyn Fn() -> Vec<Row>>;
type State = Rc<dyn Fn() -> String>;
type Drawn = Line<'static>;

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
    detail: String,
    help: String,
    words: String,
    unit: String,
    status: Option<Status>,
    changed: Option<Changed>,
}

struct Columns {
    room: usize,
    marks: usize,
}

struct Cells {
    mark: Vec<Span<'static>>,
    name: String,
    value: String,
    press: String,
    whole: bool,
}

#[derive(Default)]
struct Body {
    lines: Vec<Drawn>,
    rows: Vec<bool>,
    chosen: Range<usize>,
    named: Option<usize>,
}

pub struct Page {
    title: String,
    about: String,
    state: Option<State>,
    rows: Vec<Row>,
    fill: Option<Fill>,
    keys: Vec<(char, String, Pressed)>,
    every: Option<Duration>,
    cursor: usize,
    moved: bool,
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

pub fn usable() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb")
}

pub fn tag(status: Status, across: usize) -> Vec<Span<'static>> {
    let (square, word) = (status.square(), status.word());
    let blank = " ".repeat(across.saturating_sub(GAP + wide(&word)));
    match status {
        Status::Fail => vec![
            Span::raw(format!("{square} ")),
            inverted(word),
            Span::raw(blank),
        ],
        Status::NotRun => vec![dim(format!("{square} {word}{blank}"))],
        _ => vec![Span::raw(format!("{square} {word}{blank}"))],
    }
}

fn alone(status: Status) -> usize {
    GAP + wide(&status.word()) + GAP
}

fn marked(status: Status, text: &str, marks: usize, room: usize, most: usize) -> Vec<Drawn> {
    let lines = few(text, room.saturating_sub(marks), most);
    let lines = lines.into_iter().enumerate();
    lines
        .map(|(at, line)| {
            let mut spans = match at {
                0 => tag(status, marks),
                _ => vec![Span::raw(" ".repeat(marks))],
            };
            spans.push(match status {
                Status::NotRun => dim(line),
                _ => Span::raw(line),
            });
            inset(spans)
        })
        .collect()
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

fn begun(text: &str, filter: &str) -> bool {
    let text = text.to_lowercase();
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|word| begins(&text, word))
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

fn dim(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::DIM))
}

fn bold(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::BOLD))
}

fn inverted(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::REVERSED))
}

fn across(area: Rect) -> usize {
    (area.width as usize).saturating_sub(EDGE + 1)
}

fn inset(line: impl Into<Drawn>) -> Drawn {
    let mut line = line.into();
    line.spans.insert(0, Span::raw(" ".repeat(EDGE)));
    line
}

fn slab(text: &str, room: usize) -> Drawn {
    let text = pad(&cut(text, room), room);
    Line::from(vec![Span::raw(">"), inverted(format!(" {text} "))])
}

fn heading(text: &str, room: usize) -> Drawn {
    inset(dim(cut(&text.to_uppercase(), room)))
}

fn framed(open: &str, text: &str, close: &str) -> Vec<Span<'static>> {
    vec![dim(open), Span::raw(text.to_string()), dim(close)]
}

fn hint(keys: &str, does: &str) -> (String, String) {
    (keys.to_string(), t(does, &[]))
}

fn hints(
    own: &[(String, String)],
    leaves: (String, String),
    room: usize,
    most: usize,
) -> Vec<Drawn> {
    let size = |(keys, does): &(String, String)| wide(keys) + 1 + wide(does);
    let end = size(&leaves);
    let left = room.saturating_sub(end + APART);
    let mut own = own.to_vec();
    let mut lines = loop {
        let mut lines: Vec<(usize, Vec<Span<'static>>)> = vec![(0, Vec::new())];
        for each in &own {
            if lines
                .last()
                .is_some_and(|(used, _)| *used > 0 && used + APART + size(each) > left)
            {
                lines.push((0, Vec::new()));
            }
            if let Some((used, line)) = lines.last_mut() {
                if *used > 0 {
                    line.push(Span::raw(" ".repeat(APART)));
                    *used += APART;
                }
                line.extend([Span::raw(each.0.clone()), dim(format!(" {}", each.1))]);
                *used += size(each);
            }
        }
        let moves = own.first().is_some_and(|(keys, _)| keys == MOVES);
        let most = if moves { 1 } else { most };
        let fits = lines.len() <= most && lines.iter().all(|(used, _)| *used <= left);
        if fits || own.is_empty() {
            break lines;
        }
        own.remove(if moves { 0 } else { own.len() - 1 });
    };
    if let Some((used, line)) = lines.last_mut() {
        line.push(Span::raw(" ".repeat(room.saturating_sub(*used + end))));
        line.extend([Span::raw(leaves.0), dim(format!(" {}", leaves.1))]);
    }
    lines.into_iter().map(|(_, line)| inset(line)).collect()
}

fn answers(items: &[&str], now: &str, cursor: usize, room: usize) -> Vec<Drawn> {
    let used = t("in use", &[]).to_uppercase();
    let items = items.iter().enumerate();
    items
        .map(|(at, item)| {
            let own = at > 0 && *item == now;
            let left = room.saturating_sub(if own { wide(&used) + GAP } else { 0 });
            let item = cut(item, left);
            match (at == cursor, own) {
                (true, true) => slab(&format!("{item}  {used}"), room),
                (true, false) => slab(&item, room),
                (false, true) => inset(vec![Span::raw(item), dim(format!("  {used}"))]),
                (false, false) if at == 0 => inset(dim(item)),
                (false, false) => inset(item),
            }
        })
        .collect()
}

impl Row {
    fn build(label: &str, kind: Kind, value: String) -> Row {
        Row {
            label: label.to_string(),
            kind,
            value,
            detail: String::new(),
            help: String::new(),
            words: label.to_lowercase(),
            unit: String::new(),
            status: None,
            changed: None,
        }
    }

    pub fn heading(label: &str) -> Row {
        Row::build(label, Kind::Heading, String::new())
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

    pub fn opens(label: &str) -> Row {
        Row::button(label, "")
    }

    pub fn note(label: &str, detail: &str) -> Row {
        Row::build(label, Kind::Note, detail.to_string()).keywords(&[detail])
    }

    pub fn arrange(label: &str, value: &str, names: &[(&str, &str)]) -> Row {
        Row::build(label, Kind::Arrange(owned(names)), joined(&parts(value)))
    }

    pub fn detail(mut self, text: &str) -> Row {
        self.detail = text.to_string();
        self.keywords(&[text])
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

    fn matches(&self, filter: &str, finds: fn(&str, &str) -> bool) -> bool {
        self.selectable() && finds(&self.words, filter)
    }

    fn acts(&self) -> bool {
        !matches!(self.kind, Kind::Heading | Kind::Note)
    }

    fn turns(&self) -> bool {
        matches!(self.kind, Kind::Choice(_) | Kind::Slider { .. })
    }

    fn unset(&self) -> bool {
        matches!(self.kind, Kind::Time | Kind::Text) && self.value.is_empty()
    }

    fn cells(&self, columns: &Columns) -> Cells {
        let (room, shown) = (columns.room, self.shown());
        let mark = match self.status {
            Some(_) if shown.is_empty() => columns.marks,
            Some(status) => alone(status),
            None => 0,
        };
        let turns = if self.turns() { FRAME } else { 0 };
        let beside = match shown.is_empty() {
            true => 0,
            false => GAP + turns + wide(&shown),
        };
        let press = match self.kind {
            Kind::Button => self.value.clone(),
            _ => String::new(),
        };
        let end = match press.is_empty() {
            true => 0,
            false => GAP + FRAME + wide(&press),
        };
        let fits = mark + wide(&self.label) + beside + end <= room;
        let (press, end) = if fits {
            (press, end)
        } else {
            (String::new(), 0)
        };
        let across = room.saturating_sub(end + mark);
        let name = cut(&self.label, across.saturating_sub(beside.min(room * 3 / 5)));
        let left = across.saturating_sub(wide(&name) + GAP + turns);
        let value = if beside > 0 {
            cut(&shown, left)
        } else {
            shown.clone()
        };
        Cells {
            mark: self
                .status
                .map(|status| tag(status, mark))
                .unwrap_or_default(),
            whole: name == self.label && value == shown,
            name,
            value,
            press,
        }
    }

    fn shown(&self) -> String {
        let (full, empty) = squares();
        match &self.kind {
            Kind::Toggle => {
                let (on, off) = (t("On", &[]), t("Off", &[]));
                let across = wide(&on).max(wide(&off));
                match self.value == "yes" {
                    true => format!("{full} {}", pad(&on, across)),
                    false => format!("{empty} {}", pad(&off, across)),
                }
            }
            Kind::Choice(choices) => named(choices, &self.value).to_string(),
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
                    .clamp(0.0, 10.0) as usize;
                format!(
                    "{}{} {reading}",
                    full.repeat(filled),
                    empty.repeat(10 - filled)
                )
            }
            Kind::Button => self.detail.clone(),
            Kind::Heading | Kind::Arrange(_) => String::new(),
            Kind::Time | Kind::Text if self.unset() => t("Not set", &[]),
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
            about: String::new(),
            state: None,
            rows: Vec::new(),
            fill: None,
            keys: Vec::new(),
            every: None,
            cursor: 0,
            moved: false,
            top: 0,
            filter: String::new(),
            searching: false,
            draft: None,
            line: 0,
            at: 0,
        }
    }

    pub fn about(mut self, text: &str) -> Page {
        self.about = text.to_string();
        self
    }

    pub fn state(mut self, state: impl Fn() -> String + 'static) -> Page {
        self.state = Some(Rc::new(state));
        self
    }

    pub fn row(mut self, row: Row) -> Page {
        self.rows.push(row);
        self
    }

    pub fn heading(self, text: &str) -> Page {
        self.row(Row::heading(text))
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
        let held = self.current().map(|at| self.rows[at].label.clone());
        if let Some(fill) = &self.fill {
            self.rows = fill();
        }
        self.keep(held);
    }

    fn keep(&mut self, held: Option<String>) {
        if let Some(held) = held.filter(|_| self.moved) {
            let shown = self.shown();
            let same = shown.iter().enumerate();
            let same = same.filter(|(_, at)| self.rows[**at].label == held);
            if let Some((near, _)) = same.min_by_key(|(at, _)| at.abs_diff(self.cursor)) {
                self.cursor = near;
            }
        }
        self.settle();
    }

    fn shown(&self) -> Vec<usize> {
        let all = 0..self.rows.len();
        if self.filter.is_empty() {
            return all.collect();
        }
        let matching = |finds: fn(&str, &str) -> bool| -> Vec<usize> {
            let rows = all.clone();
            rows.filter(|at| self.rows[*at].matches(&self.filter, finds))
                .collect()
        };
        let shown = matching(begun);
        match shown.is_empty() {
            true => matching(found),
            false => shown,
        }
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
        if !self.moved {
            let first = shown.iter().position(|at| self.rows[*at].acts());
            self.cursor = first.unwrap_or(0);
        }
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
        self.moved |= !matches!(
            key.code,
            KeyCode::Char('!'..='~') | KeyCode::Esc | KeyCode::Backspace
        );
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
                self.sought();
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
            self.sought();
        } else if let Some((_, _, pressed)) = self.keys.iter().find(|(each, _, _)| *each == letter)
        {
            return Done::Press(Rc::clone(pressed));
        }
        Done::Stay
    }

    fn sought(&mut self) {
        self.moved = false;
        self.settle();
    }

    fn search(&mut self, on: bool) {
        self.searching = on;
        if !self.filter.is_empty() {
            let held = self.current().map(|at| self.rows[at].label.clone());
            self.filter.clear();
            self.moved = held.is_some();
            self.keep(held);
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
            Kind::Choice(choices) => {
                let now = choices.iter().position(|(value, _)| *value == row.value);
                let next = now.map_or(Some(0), |now| now.checked_add_signed(direction as isize));
                let Some((value, _)) = next.and_then(|next| choices.get(next)) else {
                    return Done::Stay;
                };
                row.value = value.clone();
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

    fn columns(&self, room: usize) -> Columns {
        let checks = self.rows.iter().filter(|row| row.shown().is_empty());
        let checks: Vec<Status> = checks.filter_map(|row| row.status).collect();
        let marks = match checks[..] {
            [status] => alone(status),
            _ => MARKS,
        };
        Columns { room, marks }
    }

    fn line(&self, row: &Row, focused: bool, columns: &Columns) -> Drawn {
        let (room, held) = (columns.room, focused && row.acts());
        let cells = row.cells(columns);
        if let Some(draft) = self.draft.as_ref().filter(|_| focused) {
            let field = room.saturating_sub(wide(&cells.name) + GAP);
            let typed = tail(&format!("{draft}_"), field);
            let name = inverted(format!(" {} ", cells.name));
            return Line::from(vec![Span::raw(">"), name, Span::raw(format!(" {typed}"))]);
        }
        let quiet = row.status == Some(Status::NotRun);
        let bare = cells.value.is_empty();
        let name = match (focused, quiet && bare) {
            (true, _) => bold(cells.name),
            (false, true) => dim(cells.name),
            (false, false) => Span::raw(cells.name),
        };
        let (mut left, mut end) = (vec![name], Vec::new());
        let beside = !cells.press.is_empty();
        match (bare, beside) {
            (true, _) => left.splice(0..0, cells.mark).for_each(drop),
            (false, true) => {
                left.push(Span::raw(" ".repeat(GAP)));
                left.extend(cells.mark);
                left.push(dim(cells.value));
            }
            (false, false) => {
                end.extend(cells.mark);
                match row.turns() {
                    true => end.extend(framed("‹ ", &cells.value, " ›")),
                    false if quiet || row.unset() => end.push(dim(cells.value)),
                    false => end.push(Span::raw(cells.value)),
                }
            }
        }
        if beside {
            end.extend(framed("[ ", &cells.press, " ]"));
        }
        let taken: usize = left.iter().chain(&end).map(Span::width).sum();
        left.push(Span::raw(" ".repeat(room.saturating_sub(taken))));
        left.extend(end);
        if held {
            let text: String = left.iter().map(|span| span.content.as_ref()).collect();
            return slab(&text, room);
        }
        left.insert(0, Span::raw(if focused { "> " } else { "  " }));
        Line::from(left)
    }

    fn lines(&self, at: usize, focused: bool, columns: &Columns) -> Vec<Drawn> {
        let row = &self.rows[at];
        if let Kind::Heading = row.kind {
            return vec![heading(&row.label, columns.room)];
        }
        let mut lines = vec![self.line(row, focused, columns)];
        if let Kind::Arrange(names) = &row.kind {
            let sides = [t("Left", &[]), t("Middle", &[]), t("Right", &[])];
            for (line, (side, items)) in sides.iter().zip(parts(&row.value)).enumerate() {
                let mut spans = vec![dim(format!("    {} ", pad(side, 8)))];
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

    fn said(&self, at: usize, columns: &Columns) -> Vec<String> {
        let row = &self.rows[at];
        let text = columns.room.min(TEXT);
        let shown = row.shown();
        if let Kind::Heading = row.kind {
            return Vec::new();
        }
        match (row.cells(columns).whole, shown.is_empty()) {
            (true, _) if row.help.is_empty() => Vec::new(),
            (true, _) => few(&row.help, text, 2),
            (false, true) => few(&row.label, text, 3),
            (false, false) => few(&format!("{}: {shown}", row.label), text, 3),
        }
    }

    fn leaves(&self, deep: bool) -> (String, String) {
        match (self.draft.is_some(), self.searching, deep) {
            (true, _, _) => hint("Esc", "cancel"),
            (_, true, _) => hint("Esc", "clear"),
            (_, _, true) => hint("Esc", "go back"),
            _ => hint("Esc", "close"),
        }
    }

    fn keys(&self) -> Vec<(String, String)> {
        let row = self.current().map(|at| &self.rows[at]);
        if self.draft.is_some() {
            let mut keys = vec![hint("Enter", "save")];
            if row.is_some_and(|row| matches!(row.kind, Kind::Time)) {
                keys.insert(0, hint("Up Down", "15 minutes"));
            }
            return keys;
        }
        let own = match row {
            Some(row) => match &row.kind {
                Kind::Toggle if self.searching => vec![hint("Enter", "on or off")],
                Kind::Toggle => vec![hint("Space", "on or off")],
                Kind::Choice(_) => vec![hint("Left Right", "change"), hint("Enter", "choose")],
                Kind::Slider { .. } => vec![hint("Left Right", "change")],
                Kind::Time | Kind::Text => vec![hint("Enter", "edit")],
                Kind::Button if row.value.is_empty() => vec![hint("Enter", "open")],
                Kind::Button => vec![(String::from("Enter"), row.value.to_lowercase())],
                Kind::Arrange(_)
                    if self.at >= parts(&row.value)[self.line.min(LINES - 1)].len() =>
                {
                    vec![hint("Left Right", "move"), hint("Enter", "add one")]
                }
                Kind::Arrange(_) => vec![
                    hint("Left Right", "move"),
                    hint("Shift Arrows", "move it"),
                    hint("Delete", "take it off"),
                ],
                Kind::Heading | Kind::Note => Vec::new(),
            },
            None => Vec::new(),
        };
        let mut keys = vec![hint(MOVES, "move")];
        keys.extend(own);
        if !self.searching {
            let own = self.keys.iter();
            keys.extend(own.map(|(letter, does, _)| (letter.to_string(), does.clone())));
            if self.rows.len() >= FEW {
                keys.push(hint("/", "search"));
            }
        }
        keys
    }

    fn told(&self, room: usize) -> Vec<Drawn> {
        let lines = match self.about.is_empty() {
            true => Vec::new(),
            false => few(&self.about, room, 2),
        };
        lines.into_iter().map(|line| inset(dim(line))).collect()
    }

    fn head(&self, room: usize, height: usize, place: &str) -> Vec<Drawn> {
        let mut title = vec![bold(cut(&self.title, room))];
        if self.searching {
            title.push(dim(format!("   {} ", t("Search:", &[]))));
            title.push(Span::raw(format!("{}_", self.filter)));
        }
        let state = self.state.as_ref().map(|state| state());
        let sides = [state.as_deref().unwrap_or_default(), place];
        let sides = sides.into_iter().filter(|side| !side.is_empty());
        let side = sides.collect::<Vec<_>>().join("   ");
        let mut lines = vec![inset(with_side(title, &side, room))];
        if height >= LOW {
            lines.push(Line::default());
        }
        lines
    }

    fn strip(&self, columns: &Columns, height: usize, notice: &Notice) -> Vec<Drawn> {
        let mut lines = notice.lines(columns.room);
        if height >= LOW {
            let shown = self.shown();
            let tall = shown.iter().map(|at| self.said(*at, columns).len()).max();
            let tall = tall.unwrap_or(0);
            if tall > 0 && !lines.is_empty() && height >= ROOMY {
                lines.push(Line::default());
            }
            let tall = lines.len() + tall;
            let said = self.current().map(|at| self.said(at, columns));
            lines.extend(said.into_iter().flatten().map(inset));
            lines.resize(tall.max(lines.len()), Line::default());
        }
        lines
    }

    fn body(&self, shown: &[usize], columns: &Columns) -> Body {
        let current = self.current();
        let mut body = Body::default();
        for (index, at) in shown.iter().enumerate() {
            let row = &self.rows[*at];
            let head = matches!(row.kind, Kind::Heading);
            if head && !row.label.is_empty() && !body.lines.is_empty() {
                body.lines.push(Line::default());
            }
            let focused = Some(*at) == current && index == self.cursor;
            let start = body.lines.len();
            body.lines.extend(self.lines(*at, focused, columns));
            if focused {
                body.chosen = body.named.unwrap_or(start)..body.lines.len();
            }
            body.named = head.then_some(start);
            body.rows.resize(start, false);
            body.rows.resize(body.lines.len(), !head);
        }
        if shown.is_empty() {
            let none = match self.filter.is_empty() {
                true => t("There's nothing here yet", &[]),
                false => t("Nothing matches %s", &[&self.filter]),
            };
            body.lines.push(inset(dim(none)));
            body.rows.push(true);
        }
        body
    }

    fn draw(&mut self, area: Rect, notice: &Notice, deep: bool) -> Vec<Drawn> {
        let (room, height) = (across(area), area.height as usize);
        let columns = self.columns(room);
        let shown = self.shown();
        let Body {
            mut lines,
            rows,
            chosen,
            ..
        } = self.body(&shown, &columns);
        let strip = self.strip(&columns, height, notice);
        let most = if height >= ROOMY { 2 } else { 1 };
        let keys = hints(&self.keys(), self.leaves(deep), room, most);
        let air = usize::from(height >= LOW);
        let left = height.saturating_sub(1 + air * 2 + strip.len() + keys.len());
        let apart = air.min(strip.len());
        let apart = if lines.len() == left { 0 } else { apart };
        let left = left.saturating_sub(apart).max(1);
        let place = match lines.len() > left {
            true => self.place(&shown),
            false => String::new(),
        };
        self.top = follow(self.top, &chosen, left, lines.len());
        let last = lines.len().min(self.top + left);
        let bare = rows[self.top..last].iter().rev().take_while(|row| !**row);
        let last = last - if last < lines.len() { bare.count() } else { 0 };
        let mut page = self.head(room, height, &place);
        let about = self.told(room);
        if lines.len() + about.len() <= left {
            page.splice(1..1, about);
        }
        page.extend(lines.drain(self.top..last));
        let end = height.saturating_sub(keys.len());
        if !strip.is_empty() {
            let free = end.saturating_sub(page.len() + strip.len() + apart);
            page.resize(page.len() + free.min(AIR), Line::default());
            page.extend(strip);
        }
        page.resize(end, Line::default());
        page.extend(keys);
        page
    }

    fn place(&self, shown: &[usize]) -> String {
        let stops = |shown: &[usize]| {
            let stops = shown.iter().filter(|at| self.rows[**at].selectable());
            stops.count()
        };
        let at = stops(&shown[..shown.len().min(self.cursor + 1)]);
        t("%d of %d", &[&at, &stops(shown)])
    }
}

fn with_side(mut line: Vec<Span<'static>>, side: &str, width: usize) -> Drawn {
    let used: usize = line.iter().map(Span::width).sum();
    if !side.is_empty() && used + 2 + wide(side) <= width {
        line.push(Span::raw(" ".repeat(width - used - wide(side))));
        line.push(dim(side.to_string()));
    }
    Line::from(line)
}

fn few(text: &str, width: usize, most: usize) -> Vec<String> {
    let mut lines = wrapped(text, width);
    if lines.len() > most {
        let rest = lines.split_off(most - 1).join(" ");
        lines.push(cut(&rest, width));
    }
    lines
}

fn follow(top: usize, chosen: &Range<usize>, room: usize, all: usize) -> usize {
    let near = top.max(chosen.end.saturating_sub(room)).min(chosen.start);
    let next = match near.abs_diff(top) > room / 2 {
        true => chosen.start.saturating_sub(room / 2),
        false => near,
    };
    next.min(all.saturating_sub(room))
}

impl Notice {
    fn lines(&self, room: usize) -> Vec<Drawn> {
        let text = room.min(TEXT);
        match self.status {
            _ if self.text.is_empty() => Vec::new(),
            Some(status) => marked(status, &self.text, alone(status), text, 3),
            None => few(&self.text, text, 3).into_iter().map(inset).collect(),
        }
    }
}

fn leave() -> io::Result<()> {
    if console() {
        execute!(io::stdout(), Clear(ClearType::All), cursor::MoveTo(0, 0))?;
    }
    execute!(io::stdout(), LeaveAlternateScreen, cursor::Show)
}

fn restore() {
    let _ = terminal::disable_raw_mode();
    let _ = leave();
}

extern "C" fn ended(signal: libc::c_int) {
    if ACTIVE.load(Ordering::SeqCst) {
        if let Some(saved) = SAVED.get() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, saved) };
        }
        let write = |bytes: &[u8]| unsafe {
            libc::write(libc::STDOUT_FILENO, bytes.as_ptr().cast(), bytes.len())
        };
        if BARE.load(Ordering::SeqCst) {
            write(WIPE);
        }
        write(LEAVE);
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
        BARE.store(console(), Ordering::SeqCst);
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

enum Step {
    Mark(Status, String),
    Rule(String),
    Words(String),
    Note(String),
}

struct Following {
    steps: Vec<Step>,
    progress: Option<(String, u64, u64)>,
    log: Vec<String>,
    since: Instant,
    ended: Option<bool>,
}

impl Following {
    fn new() -> Following {
        Following {
            steps: Vec::new(),
            progress: None,
            log: Vec::new(),
            since: Instant::now(),
            ended: None,
        }
    }

    fn running(&mut self) -> Option<&mut Step> {
        let mut steps = self.steps.iter_mut().rev();
        steps.find(|step| matches!(step, Step::Mark(Status::Running, _)))
    }

    fn finish(&mut self, status: Status) {
        if let Some(Step::Mark(mark, _)) = self.running() {
            *mark = status;
        }
    }

    fn told(&mut self, status: Status, text: String) {
        let step = Step::Mark(status, text);
        match self.running() {
            Some(running) => *running = step,
            None => self.steps.push(step),
        }
        self.progress = None;
    }

    fn met(&mut self, text: String) {
        let mut steps = self.steps.iter();
        let running = steps.rposition(|step| matches!(step, Step::Mark(Status::Running, _)));
        let at = running.unwrap_or(self.steps.len());
        self.steps.insert(at, Step::Mark(Status::Warn, text));
    }

    fn last(&self) -> Option<(Status, &str)> {
        self.steps.iter().rev().find_map(|step| match step {
            Step::Mark(status, text) => Some((*status, text.as_str())),
            _ => None,
        })
    }

    fn above(&self) -> Vec<String> {
        let last = self.steps.iter().rev().map_while(|step| match step {
            Step::Mark(Status::Warn, text) | Step::Words(text) => Some(text.clone()),
            _ => None,
        });
        let mut last: Vec<String> = last.take(ABOVE).collect();
        last.reverse();
        last
    }

    fn heard(&mut self, event: &Event) {
        let text = event.text.clone();
        match event.kind {
            Said::Busy => {
                self.finish(Status::Pass);
                self.progress = None;
                self.steps.push(Step::Mark(Status::Running, text));
            }
            Said::Done => self.finish(Status::Pass),
            Said::Ok => self.told(Status::Pass, text),
            Said::Warn if !event.items.is_empty() => self.met(text),
            Said::Warn => self.told(Status::Warn, text),
            Said::Fail => self.told(Status::Fail, text),
            Said::Skip => self.told(Status::NotRun, text),
            Said::Rule => self.steps.push(Step::Rule(text)),
            Said::Result => {
                let status = event.items.last().and_then(|word| Status::from_caps(word));
                match status {
                    Some(status) => self.told(status, text),
                    None => self.steps.push(Step::Words(text)),
                }
            }
            Said::Text => self.steps.push(Step::Words(text)),
            Said::Note => self.steps.push(Step::Note(text)),
            Said::Progress => self.progress = Some((text, event.done, event.total)),
            Said::Log => {
                self.log.extend(text.lines().map(String::from));
                let extra = self.log.len().saturating_sub(KEPT);
                self.log.drain(..extra);
            }
            Said::Choose | Said::Input | Said::Password => {}
        }
    }

    fn keys(&self) -> Vec<(String, String)> {
        match self.log.is_empty() {
            true => Vec::new(),
            false => vec![hint("L", "show the log")],
        }
    }

    fn step(&self, step: &Step, room: usize) -> Vec<Drawn> {
        let across = room.min(MARKS + TEXT);
        let under = |text: &str| few(text, across.saturating_sub(MARKS), 3).into_iter();
        let start = || Span::raw(" ".repeat(MARKS));
        match step {
            Step::Rule(text) => vec![Line::default(), heading(text, room)],
            Step::Mark(status, words) => {
                let mut lines = marked(*status, words, MARKS, across, 3);
                let beat = self.since.elapsed().as_millis() / BEAT.as_millis() % 2 == 1;
                if *status == Status::Running && beat {
                    for span in &mut lines[0].spans {
                        span.content = span.content.replacen('▩', "▦", 1).into();
                    }
                }
                lines
            }
            Step::Words(words) => under(words)
                .map(|line| inset(vec![start(), Span::raw(line)]))
                .collect(),
            Step::Note(words) => under(words)
                .map(|line| inset(vec![start(), dim(line)]))
                .collect(),
        }
    }

    fn lines(
        &self,
        title: &str,
        area: Rect,
        own: &[(String, String)],
        leaves: (String, String),
    ) -> Vec<Drawn> {
        let (room, height) = (across(area), area.height as usize);
        let mut head = vec![inset(bold(cut(title, room))), Line::default()];
        let mut steps: Vec<Drawn> = Vec::new();
        for step in &self.steps {
            steps.extend(self.step(step, room));
        }
        if steps.first().is_some_and(|line| line.width() == 0) {
            steps.remove(0);
        }
        if let Some((text, done, total)) = &self.progress {
            let start = || Span::raw(" ".repeat(MARKS));
            let text = cut(text, room.saturating_sub(MARKS));
            steps.push(inset(vec![start(), Span::raw(bar(*done, *total))]));
            steps.push(inset(vec![start(), dim(text)]));
        }
        let keys = hints(own, leaves, room, 1);
        let left = height.saturating_sub(head.len() + keys.len() + 1);
        let most = match self.ended {
            None => 6,
            Some(false) => 12,
            Some(true) => 0,
        };
        let free = left.saturating_sub(steps.len() + 1).min(most);
        let skip = steps.len().saturating_sub(left);
        head.extend(steps.into_iter().skip(skip));
        if free > 1 && !self.log.is_empty() {
            head.push(Line::default());
            let start = self.log.len().saturating_sub(free);
            let log = self.log[start..].iter();
            head.extend(log.map(|line| inset(dim(cut(line, room)))));
        }
        head.resize(height.saturating_sub(keys.len()), Line::default());
        head.extend(keys);
        head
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

    fn paint(&mut self, across: usize, lines: impl FnOnce(Rect) -> Vec<Drawn>) -> io::Result<()> {
        self.terminal.draw(|frame| {
            let whole = frame.area();
            let width = whole.width.min(across as u16);
            let x = (whole.width - width) / 2;
            let area = Rect { x, width, ..whole };
            let mut lines = lines(area);
            for span in lines.iter_mut().flat_map(|line| line.spans.iter_mut()) {
                if span.content.chars().any(char::is_control) {
                    span.content = events::clean(&span.content).into_owned().into();
                }
            }
            frame.render_widget(Paragraph::new(lines), area);
            if console() {
                for cell in &mut frame.buffer_mut().content {
                    let fancy = PLAIN.iter().find(|(fancy, _)| *fancy == cell.symbol());
                    if let Some((_, plain)) = fancy {
                        cell.set_symbol(plain);
                    }
                }
            }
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
            self.paint(PAGE, |area| page.draw(area, &notice, deep))?;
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
                    let now = named(&choices, &page.rows[at].value);
                    if let Some(label) = self.choose_from(&title, &[], &labels, [now, ""])? {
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
        self.choose_or(title, lines, items, "")
    }

    pub fn choose_or(
        &mut self,
        title: &str,
        lines: &[&str],
        items: &[&str],
        leave: &str,
    ) -> io::Result<Option<String>> {
        self.choose_from(title, lines, items, ["", leave])
    }

    fn choose_from(
        &mut self,
        title: &str,
        lines: &[&str],
        items: &[&str],
        [now, leave]: [&str; 2],
    ) -> io::Result<Option<String>> {
        let back = match leave {
            "" => t("Go back", &[]),
            leave => leave.to_string(),
        };
        let mut asking = Asking {
            title,
            lines,
            now,
            leave,
            many: items.len() >= FEW,
            filter: String::new(),
            top: 0,
        };
        let first = items.iter().position(|item| *item == now);
        let mut cursor = first.map_or(0, |at| at + 1);
        loop {
            let filter = asking.filter.clone();
            let mut all = vec![back.as_str()];
            all.extend(items.iter().copied().filter(|item| found(item, &filter)));
            cursor = cursor.min(all.len() - 1);
            self.paint(PAGE, |area| asking.lines(&all, cursor, area))?;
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
                    asking.filter.clear();
                    cursor = 0;
                }
                KeyCode::Esc => return Ok(None),
                _ if control(&key, 'c') => return Ok(None),
                KeyCode::Backspace if !filter.is_empty() => {
                    asking.filter.pop();
                    cursor = 0;
                }
                KeyCode::Enter if cursor == 0 => return Ok(None),
                KeyCode::Enter => return Ok(Some(all[cursor].to_string())),
                _ if !asking.many => {}
                _ => {
                    if let Some(letter) = typed(&key) {
                        asking.filter.push(letter);
                        let left = items.iter().any(|item| found(item, &asking.filter));
                        cursor = usize::from(left);
                    }
                }
            }
        }
    }

    pub fn confirm(&mut self, title: &str, lines: &[&str], yes: &str) -> io::Result<bool> {
        self.confirm_or(title, lines, yes, "")
    }

    pub fn confirm_or(
        &mut self,
        title: &str,
        lines: &[&str],
        yes: &str,
        leave: &str,
    ) -> io::Result<bool> {
        let given = self.choose_or(title, lines, &[yes], leave)?;
        Ok(given.as_deref() == Some(yes))
    }

    fn field(
        &mut self,
        title: &str,
        above: &[&str],
        value: &str,
        ends: [&str; 2],
        secret: bool,
    ) -> io::Result<Option<String>> {
        let mut text = value.to_string();
        loop {
            let shown = match secret {
                true => "*".repeat(text.chars().count()),
                false => text.clone(),
            };
            self.paint(PAGE, |area| written(title, above, &shown, ends, area))?;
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
        self.input_or(title, lines, value, [enter, ""])
    }

    pub fn input_or(
        &mut self,
        title: &str,
        lines: &[&str],
        value: &str,
        ends: [&str; 2],
    ) -> io::Result<Option<String>> {
        self.field(title, lines, value, ends, false)
    }

    pub fn password(&mut self, title: &str) -> io::Result<Option<String>> {
        self.field(title, &[], "", [&t("go on", &[]), ""], true)
    }

    pub fn view(&mut self, title: &str, lines: &[String]) -> io::Result<()> {
        let mut top = 0usize;
        let longest = lines.iter().map(|line| wide(line)).max().unwrap_or(0);
        let page = PAGE.max(longest + EDGE + 1);
        loop {
            let size = self.terminal.size()?;
            let room = page.min(size.width as usize).saturating_sub(EDGE + 1);
            let tall = (size.height as usize).saturating_sub(4).max(1);
            let all: Vec<String> = lines.iter().flat_map(|line| wrapped(line, room)).collect();
            let last = all.len().saturating_sub(tall);
            top = top.min(last);
            let mut keys = Vec::new();
            let mut place = String::new();
            if last > 0 {
                keys.push(hint("Up Down", "scroll"));
                place = t("%d of %d", &[&(top + tall).min(all.len()), &all.len()]);
            }
            self.paint(page, |_| {
                let title = vec![bold(cut(title, room))];
                let mut shown = vec![inset(with_side(title, &place, room)), Line::default()];
                let lines = all.iter().skip(top).take(tall);
                shown.extend(lines.cloned().map(inset));
                shown.resize(tall + 3, Line::default());
                shown.extend(hints(&keys, hint("Esc", "go back"), room, 1));
                shown
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Up => top = top.saturating_sub(1),
                KeyCode::Down => top = (top + 1).min(last),
                KeyCode::PageUp => top = top.saturating_sub(tall),
                KeyCode::PageDown | KeyCode::Char(' ') => top = (top + tall).min(last),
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
        leave()
    }

    fn resume(&mut self) -> io::Result<()> {
        if let Some(kept) = self.kept.take() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &kept) };
        }
        unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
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
        let (events, first) = self.started(root)?;
        self.followed(title, events, first)
    }

    pub fn change(&mut self, title: &str, root: Root) -> io::Result<Ending> {
        let (events, first) = self.started(root)?;
        let (ending, seen) = self.watched(title, events, first)?;
        if let Some((status, text)) = seen.last() {
            self.told(status, text);
        }
        Ok(ending)
    }

    fn started(&mut self, root: Root) -> io::Result<(Events, Option<Event>)> {
        if !privilege::pkexec() {
            return Ok((root.run()?, None));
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
        Ok((events, first))
    }

    fn followed(
        &mut self,
        title: &str,
        events: Events,
        first: Option<Event>,
    ) -> io::Result<Ending> {
        let (ending, seen) = self.watched(title, events, first)?;
        let keys = seen.keys();
        loop {
            self.paint(PAGE, |area| {
                seen.lines(title, area, &keys, hint("Enter", "close"))
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Enter | KeyCode::Esc => return Ok(ending),
                KeyCode::Char('l' | 'L') if !seen.log.is_empty() => self.view(title, &seen.log)?,
                _ => {}
            }
        }
    }

    fn watched(
        &mut self,
        title: &str,
        mut events: Events,
        mut first: Option<Event>,
    ) -> io::Result<(Ending, Following)> {
        let mut seen = Following::new();
        let mut stopping = false;
        let mut drawn = Instant::now();
        loop {
            let event = match first.take() {
                Some(event) => Some(event),
                None => events.wait(TICK),
            };
            if let Some(event) = event {
                if event.kind.asks() {
                    let above = seen.above();
                    let above: Vec<&str> = above.iter().map(String::as_str).collect();
                    let given = match event.kind {
                        Said::Choose => {
                            let items: Vec<&str> = event.items.iter().map(String::as_str).collect();
                            self.choose_or(&event.text, &above, &items, &event.leave)?
                        }
                        Said::Password => self.password(&event.text)?,
                        _ => self.input_or(
                            &event.text,
                            &above,
                            "",
                            [&t("go on", &[]), &event.leave],
                        )?,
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
                if drawn.elapsed() < TICK {
                    continue;
                }
            }
            if events.ended() {
                break;
            }
            drawn = Instant::now();
            let keys = seen.keys();
            self.paint(PAGE, |area| {
                seen.lines(title, area, &keys, hint("Esc", "stop"))
            })?;
            if let Some(key) = self.key(Some(Duration::ZERO))? {
                match key.code {
                    KeyCode::Esc if !stopping => {
                        let stop = t("Stop", &[]);
                        if self.confirm(&t("Stop it?", &[]), &[], &stop)? {
                            stopping = true;
                            events.stop();
                        }
                    }
                    KeyCode::Char('l' | 'L') if !seen.log.is_empty() => {
                        self.view(title, &seen.log)?
                    }
                    _ => {}
                }
            }
        }
        let unheard = events.pkexec && !events.spoke;
        let ending = events.end();
        let refused = unheard && matches!(ending.code, Some(DISMISSED | NOT_ALLOWED));
        seen.progress = None;
        seen.ended = Some(ending.ok());
        if ending.ok() {
            seen.finish(Status::Pass);
        } else {
            let mut marks = seen.steps.iter();
            let failed = marks.any(|step| matches!(step, Step::Mark(Status::Fail, _)));
            let none = "No password was given, so nothing changed";
            let why = match refused {
                true => t(none, &[]),
                false => ending.to_string(),
            };
            let mark = match ending.stopped && !ending.timed_out {
                true if ending.left => Status::Warn,
                true => Status::NotRun,
                false => Status::Fail,
            };
            let said = mark == Status::NotRun && seen.last().is_some_and(|last| last.0 == mark);
            seen.finish(mark);
            if !failed && !said {
                seen.told(mark, why);
            }
        }
        if !ending.errors.is_empty() {
            seen.log.extend(ending.errors.lines().map(String::from));
        }
        Ok((ending, seen))
    }
}

struct Asking<'a> {
    title: &'a str,
    lines: &'a [&'a str],
    now: &'a str,
    leave: &'a str,
    many: bool,
    filter: String,
    top: usize,
}

fn asked(title: &str, lines: &[&str], room: usize) -> Vec<Drawn> {
    let text = room.min(TEXT);
    let title = few(title, text, 4).into_iter();
    let mut asked: Vec<Drawn> = title.map(|line| inset(bold(line))).collect();
    asked.push(Line::default());
    for line in lines {
        asked.extend(wrapped(line, text).into_iter().map(inset));
    }
    if !lines.is_empty() {
        asked.push(Line::default());
    }
    asked
}

fn escape(leave: &str) -> (String, String) {
    match leave {
        "" => hint("Esc", "go back"),
        leave => ("Esc".to_string(), leave.to_lowercase()),
    }
}

fn written(
    title: &str,
    above: &[&str],
    shown: &str,
    [enter, leave]: [&str; 2],
    area: Rect,
) -> Vec<Drawn> {
    let (room, height) = (across(area), area.height as usize);
    let enter = (String::from("Enter"), enter.to_string());
    let keys = hints(&[enter], escape(leave), room, 1);
    let mut lines = asked(title, above, room);
    lines.truncate(height.saturating_sub(1 + keys.len()));
    let shown = tail(&format!("{shown}_"), room);
    lines.push(Line::from(format!("> {shown}")));
    lines.resize(height.saturating_sub(keys.len()), Line::default());
    lines.extend(keys);
    lines
}

impl Asking<'_> {
    fn lines(&mut self, all: &[&str], cursor: usize, area: Rect) -> Vec<Drawn> {
        let (room, height) = (across(area), area.height as usize);
        let mut keys = vec![hint(MOVES, "move"), hint("Enter", "choose")];
        if self.many {
            keys.push(hint("Type", "to search"));
        }
        let leaves = match self.filter.is_empty() {
            true => escape(self.leave),
            false => hint("Esc", "clear"),
        };
        let keys = hints(&keys, leaves, room, 1);
        let mut head = asked(self.title, self.lines, room);
        if !self.filter.is_empty() {
            let search = format!("{} ", t("Search:", &[]));
            let typed = Span::raw(format!("{}_", self.filter));
            head.push(inset(vec![dim(search), typed]));
            head.push(Line::default());
        }
        let foot = keys.len() + 1;
        head.truncate(height.saturating_sub(foot + all.len().min(3)).max(1));
        let left = height.saturating_sub(head.len() + foot).max(1);
        self.top = follow(self.top, &(cursor..cursor + 1), left, all.len());
        if all.len() > left {
            let place = t("%d of %d", &[&cursor, &(all.len() - 1)]);
            let first = std::mem::take(&mut head[0]).spans;
            head[0] = with_side(first, &place, EDGE + room);
        }
        let items = answers(all, self.now, cursor, room).into_iter();
        head.extend(items.skip(self.top).take(left));
        head.resize(height.saturating_sub(keys.len()), Line::default());
        head.extend(keys);
        head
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
