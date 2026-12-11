use std::io;
use std::time::{Duration, SystemTime};

use super::{Bus, Props, Watch, number, text};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DUNST: &str = "org.dunstproject.cmd0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    pub at: SystemTime,
}

#[derive(Clone, Debug)]
pub struct Dunst {
    bus: Bus,
}

fn booted() -> Duration {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) } != 0 {
        return Duration::ZERO;
    }
    Duration::new(
        u64::try_from(now.tv_sec).unwrap_or(0),
        u32::try_from(now.tv_nsec).unwrap_or(0),
    )
}

fn note(props: &Props, now: SystemTime, booted: Duration) -> Note {
    let urgency = match text(props, "urgency").to_ascii_uppercase().as_str() {
        "LOW" => Urgency::Low,
        "CRITICAL" => Urgency::Critical,
        _ => Urgency::Normal,
    };
    Note {
        id: number::<i32>(props, "id")
            .and_then(|id| u32::try_from(id).ok())
            .unwrap_or(0),
        app: text(props, "appname"),
        summary: text(props, "summary"),
        body: text(props, "body"),
        urgency,
        at: number::<i64>(props, "timestamp")
            .and_then(|micros| u64::try_from(micros).ok())
            .map(Duration::from_micros)
            .and_then(|at| now.checked_sub(booted.saturating_sub(at)))
            .unwrap_or(now),
    }
}

impl Dunst {
    pub fn new(bus: &Bus) -> Dunst {
        Dunst { bus: bus.clone() }
    }

    pub fn paused(&self) -> io::Result<bool> {
        self.bus.property(SERVICE, PATH, DUNST, "paused")
    }

    pub fn pause(&self, on: bool) -> io::Result<()> {
        self.bus.set(SERVICE, PATH, DUNST, "paused", on)
    }

    pub fn waiting(&self) -> io::Result<u32> {
        self.bus.property(SERVICE, PATH, DUNST, "waitingLength")
    }

    pub fn shown(&self) -> io::Result<u32> {
        self.bus.property(SERVICE, PATH, DUNST, "displayedLength")
    }

    pub fn history(&self) -> io::Result<Vec<Note>> {
        let notes: Vec<Props> =
            self.bus
                .call(SERVICE, PATH, DUNST, "NotificationListHistory", &())?;
        let now = SystemTime::now();
        let booted = booted();
        let mut notes: Vec<Note> = notes.iter().map(|props| note(props, now, booted)).collect();
        notes.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
        Ok(notes)
    }

    pub fn clear(&self) -> io::Result<()> {
        self.bus
            .call(SERVICE, PATH, DUNST, "NotificationClearHistory", &())
    }

    pub fn close_all(&self) -> io::Result<()> {
        self.bus
            .call(SERVICE, PATH, DUNST, "NotificationCloseAll", &())
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
