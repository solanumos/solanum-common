use std::borrow::Cow;
use std::env;
use std::io::{self, IsTerminal, Write};

use crate::events::{self, Event, Kind};
use crate::status::{Status, console};
use crate::text::{pad, wide, wrapped};
use crate::words::t;

const TEXT: usize = 84;
const PLAIN: usize = 78;
const CELL: usize = 44;
const MARKS: usize = 11;
const BAR: u64 = 24;
const GAP: &str = "  ";
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn width() -> Option<usize> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    let told = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0;
    (told && size.ws_col > 0).then_some(size.ws_col.into())
}

pub fn lit() -> bool {
    let named = |key: &str| env::var_os(key).filter(|value| !value.is_empty());
    let dumb = named("TERM").is_none_or(|term| term == "dumb");
    io::stdout().is_terminal() && !dumb && named("NO_COLOR").is_none()
}

fn inked(code: &str, text: &str) -> String {
    match lit() && !text.is_empty() {
        true => format!("\x1b[{code}m{text}\x1b[0m"),
        false => text.to_string(),
    }
}

pub fn bold(text: &str) -> String {
    inked("1", text)
}

pub fn quiet(text: &str) -> String {
    inked("2", text)
}

fn plain(text: &str) -> String {
    text.to_string()
}

fn seen(text: &str) -> Cow<'_, str> {
    match io::stdout().is_terminal() {
        true => events::clean(text),
        false => Cow::Borrowed(text),
    }
}

fn flowed(text: &str, indent: usize) -> Vec<String> {
    let text = text.trim_end().split('\n').map(seen);
    let Some(width) = width() else {
        return text.map(Cow::into_owned).collect();
    };
    let room = width.min(TEXT + indent).saturating_sub(indent).max(24);
    let mut lines = Vec::new();
    for line in text {
        let longest = line.split(' ').map(wide).max().unwrap_or(0);
        lines.extend(wrapped(&line, room.max(longest)));
    }
    lines
}

pub fn folded(text: &str, indent: usize) -> String {
    let lines = wrapped(text, PLAIN.saturating_sub(indent));
    lines.join(&format!("\n{}", " ".repeat(indent)))
}

fn put(indent: usize, text: &str, ink: fn(&str) -> String) {
    for line in flowed(text, indent) {
        println!("{}{}", " ".repeat(indent), ink(&line));
    }
}

pub fn heading(text: &str) {
    match lit() {
        true => put(0, &text.to_uppercase(), quiet),
        false => put(0, text, plain),
    }
}

pub fn strong(text: &str) {
    put(0, text, bold);
}

pub fn line(indent: usize, text: &str) {
    put(indent, text, plain);
}

pub fn aside(indent: usize, text: &str) {
    put(indent, text, quiet);
}

pub fn indent() -> usize {
    if lit() { 0 } else { GAP.len() }
}

pub fn under() -> usize {
    if lit() { MARKS } else { 10 }
}

fn alone(status: Status) -> usize {
    wide(status.square()) + 1 + wide(&status.word()) + GAP.len()
}

fn tag(status: Status, across: usize) -> String {
    let (square, word) = (status.square(), status.word());
    let blank = " ".repeat(across.saturating_sub(wide(square) + 1 + wide(&word)));
    match status {
        Status::Fail => format!("{square} {}{blank}", inked("7", &word)),
        Status::NotRun => quiet(&format!("{square} {word}{blank}")),
        _ => format!("{square} {word}{blank}"),
    }
}

fn put_marked(indent: usize, status: Status, across: usize, text: &str) {
    let ink = match status {
        Status::NotRun => quiet,
        _ => plain,
    };
    let start = " ".repeat(indent);
    for (at, line) in flowed(text, indent + across).into_iter().enumerate() {
        let mark = match at {
            0 => tag(status, across),
            _ => " ".repeat(across),
        };
        println!("{start}{mark}{}", ink(&line));
    }
}

pub fn marked(status: Status, text: &str) {
    put_marked(0, status, alone(status), text);
}

pub fn listed(status: Status, text: &str) {
    let across = match lit() {
        true => MARKS,
        false => alone(status),
    };
    put_marked(indent(), status, across, text);
}

pub fn columns<Cell: AsRef<str>>(indent: usize, rows: &[Vec<Cell>]) {
    let clean = |row: &Vec<Cell>| {
        let cells = row.iter().map(|cell| seen(cell.as_ref()).into_owned());
        cells.collect::<Vec<_>>()
    };
    let rows: Vec<Vec<String>> = rows.iter().map(clean).collect();
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |at: usize| {
        let cells = rows.iter().filter_map(|row| row.get(at));
        let cells = cells.map(|cell| wide(cell));
        cells.filter(|wide| *wide <= CELL).max().unwrap_or(0)
    };
    let widths: Vec<usize> = (0..count).map(widest).collect();
    for row in &rows {
        let cells = row.iter().zip(&widths);
        let cells = cells.map(|(cell, width)| pad(cell, *width));
        let line = cells.collect::<Vec<_>>().join(GAP);
        println!("{}{}", " ".repeat(indent), line.trim_end());
    }
}

pub fn pairs(indent: usize, rows: &[(String, String)]) {
    let start = " ".repeat(indent);
    if !lit() {
        for (name, value) in rows {
            let value: Vec<Cow<str>> = value.split('\n').map(seen).collect();
            println!("{start}{}: {}", seen(name), value.join("\n"));
        }
        return;
    }
    let names = rows.iter().map(|(name, _)| wide(&seen(name)));
    let widest = names.filter(|wide| *wide <= CELL).max().unwrap_or(0);
    for (name, value) in rows {
        let name = format!("{start}{}{GAP}", pad(&seen(name), widest));
        for (at, line) in flowed(value, wide(&name)).iter().enumerate() {
            match at {
                0 => println!("{name}{line}"),
                _ => println!("{}{line}", " ".repeat(wide(&name))),
            }
        }
    }
}

pub fn when(at: i64) -> String {
    let time: libc::time_t = at;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&time, &mut parts) };
    let named = |names: &[&str], at: libc::c_int| {
        let at = usize::try_from(at).unwrap_or(0).min(names.len() - 1);
        t(names[at], &[])
    };
    format!(
        "{} {} {} {} {:02}:{:02}",
        named(&DAYS, parts.tm_wday),
        parts.tm_mday,
        named(&MONTHS, parts.tm_mon),
        parts.tm_year + 1900,
        parts.tm_hour,
        parts.tm_min
    )
}

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    match bytes {
        1 => return t("1 byte", &[]),
        0..1000 => return t("%d bytes", &[&bytes]),
        _ => {}
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn titled(lines: &[&str], at: usize) -> bool {
    let shown = |at: usize| lines.get(at).copied().unwrap_or("");
    let flat = |line: &str| !line.is_empty() && !line.starts_with(' ');
    let free = at == 0 || shown(at - 1).is_empty();
    free && flat(shown(at)) && shown(at + 1).starts_with(' ')
}

pub fn help(text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    for (at, line) in lines.iter().enumerate() {
        match line.split_once(": ") {
            Some((name, does)) if at == 0 => println!("{}: {does}", bold(name)),
            _ if titled(&lines, at) && lit() => {
                println!("{GAP}{}", quiet(&line.to_uppercase()))
            }
            _ => println!("{line}"),
        }
    }
}

fn entries<'a>(help: &'a str, word: &str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut within = false;
    for line in help.lines() {
        let own = line.strip_prefix(GAP).filter(|line| !line.is_empty());
        within = match own {
            Some(own) if !own.starts_with(' ') => {
                let mut more = true;
                let names = own.split(' ').take_while(|name| {
                    let named = more;
                    more = name.ends_with(',');
                    named
                });
                let mut names = names.map(|name| name.trim_end_matches(','));
                names.any(|name| name == word)
            }
            Some(_) => within,
            None => false,
        };
        if within {
            found.push(line);
        }
    }
    found
}

pub fn misused(program: &str, help: &str, words: &[&str]) {
    let Some(first) = words.first() else {
        eprintln!("{help}");
        return;
    };
    let entries = entries(help, first);
    let see = format!("{program} --help");
    match (entries.is_empty(), first.starts_with('-')) {
        (true, true) => eprintln!("{program}: {}", t("there's no option %s", &[first])),
        (true, false) => eprintln!("{program}: {}", t("there's no command %s", &[first])),
        (false, _) => {
            eprintln!("{program}: {}", t("%s takes other words:", &[first]));
            entries.iter().for_each(|line| eprintln!("{line}"));
        }
    }
    eprintln!("{}", t("%s lists all there is", &[&see]));
}

pub(crate) fn squares() -> (&'static str, &'static str) {
    match console() {
        true => ("█", "░"),
        false => ("■", "□"),
    }
}

pub(crate) fn bar(done: u64, total: u64) -> String {
    let total = total.max(1);
    let done = done.min(total);
    let filled = done * BAR / total;
    let (full, empty) = squares();
    format!(
        "{}{} {:>3}%",
        full.repeat(filled as usize),
        empty.repeat((BAR - filled) as usize),
        done * 100 / total
    )
}

#[derive(Default)]
pub struct Told {
    busy: Option<String>,
    moving: bool,
    spoke: bool,
}

impl Told {
    pub fn new() -> Told {
        Told::default()
    }

    pub fn still(&mut self) {
        if std::mem::take(&mut self.moving) {
            print!("\r\x1b[K");
            let _ = io::stdout().flush();
        }
    }

    fn passing(&mut self, text: &str) {
        self.still();
        let room = width().unwrap_or(80).saturating_sub(1);
        let mut line = String::new();
        for letter in events::clean(text).chars() {
            let mut next = line.clone();
            next.push(letter);
            if wide(&next) > room {
                break;
            }
            line = next;
        }
        print!("{line}");
        let _ = io::stdout().flush();
        self.moving = true;
    }

    fn again(&mut self) {
        if let Some(text) = &self.busy {
            let line = format!("{}{text}", tag(Status::Running, MARKS));
            self.passing(&line);
        }
    }

    fn settle(&mut self, status: Status) {
        self.still();
        if let Some(text) = self.busy.take() {
            self.said(status, &text);
        }
    }

    pub fn heard(&mut self, event: &Event) -> bool {
        if !lit() {
            return false;
        }
        let text = event.text.as_str();
        match event.kind {
            Kind::Busy => {
                self.settle(Status::Pass);
                self.busy = Some(text.to_string());
                self.again();
            }
            Kind::Done => self.settle(Status::Pass),
            Kind::Progress => {
                let shown = format!("{}  {text}", bar(event.done, event.total));
                self.passing(&shown);
            }
            Kind::Ok => self.said(Status::Pass, text),
            Kind::Warn if !event.items.is_empty() => {
                self.still();
                self.spoke = true;
                listed(Status::Warn, text);
                self.again();
            }
            Kind::Warn => self.said(Status::Warn, text),
            Kind::Fail => self.said(Status::Fail, text),
            Kind::Skip => self.said(Status::NotRun, text),
            Kind::Result => {
                let last = event.items.last().and_then(|word| Status::from_caps(word));
                match last {
                    Some(status) => self.said(status, text),
                    None => self.plain(text),
                }
            }
            Kind::Rule => {
                self.settle(Status::Pass);
                if std::mem::replace(&mut self.spoke, true) {
                    println!();
                }
                heading(text);
            }
            Kind::Note => {
                self.still();
                aside(MARKS, text);
                self.again();
            }
            Kind::Text => self.plain(text),
            Kind::Log | Kind::Choose | Kind::Input | Kind::Password => {}
        }
        true
    }

    fn said(&mut self, status: Status, text: &str) {
        self.still();
        self.busy = None;
        self.spoke = true;
        listed(status, text);
    }

    fn plain(&mut self, text: &str) {
        self.still();
        self.spoke = true;
        line(0, text);
        self.again();
    }

    pub fn end(&mut self, ok: bool) {
        self.settle(if ok { Status::Pass } else { Status::Fail });
        let _ = io::stdout().flush();
    }
}
