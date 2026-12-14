use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant, SystemTime};

use zbus::zvariant::Value;

use super::{Bus, Props, Watch, number, rule, text};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DUNST: &str = "org.dunstproject.cmd0";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub app: String,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    pub actions: Vec<(String, String)>,
    pub seconds: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Clicked(String),
    Closed,
    Waited,
}

#[derive(Clone, Debug)]
pub struct Dunst {
    bus: Bus,
}

impl Urgency {
    fn byte(self) -> u8 {
        match self {
            Urgency::Low => 0,
            Urgency::Normal => 1,
            Urgency::Critical => 2,
        }
    }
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

impl Notice {
    pub fn new(app: &str, summary: &str, body: &str) -> Notice {
        Notice {
            app: app.to_string(),
            summary: summary.to_string(),
            body: body.to_string(),
            urgency: Urgency::Normal,
            actions: Vec::new(),
            seconds: None,
        }
    }

    pub fn urgency(mut self, urgency: Urgency) -> Notice {
        self.urgency = urgency;
        self
    }

    pub fn action(mut self, key: &str, label: &str) -> Notice {
        self.actions.push((key.to_string(), label.to_string()));
        self
    }

    pub fn seconds(mut self, seconds: u32) -> Notice {
        self.seconds = Some(seconds);
        self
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

    pub fn notify(&self, notice: &Notice) -> io::Result<u32> {
        let mut actions = Vec::new();
        for (key, label) in &notice.actions {
            actions.push(key.as_str());
            actions.push(label.as_str());
        }
        let mut hints: HashMap<&str, Value> = HashMap::new();
        hints.insert("urgency", Value::from(notice.urgency.byte()));
        let timeout = notice.seconds.map_or(-1, |seconds| {
            i32::try_from(seconds.saturating_mul(1000)).unwrap_or(i32::MAX)
        });
        self.bus.call(
            SERVICE,
            PATH,
            NOTIFICATIONS,
            "Notify",
            &(
                notice.app.as_str(),
                0u32,
                "",
                notice.summary.as_str(),
                notice.body.as_str(),
                actions,
                hints,
                timeout,
            ),
        )
    }

    pub fn ask(&self, notice: &Notice, limit: Duration) -> io::Result<Answer> {
        let mut watch = self.bus.watch_rules(&[rule(&format!(
            "type='signal',interface='{NOTIFICATIONS}',path='{PATH}'"
        ))?])?;
        let id = self.notify(notice)?;
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(signal) = watch.wait(left)? else {
                return Ok(Answer::Waited);
            };
            let body = signal.message.body();
            match signal.member.as_str() {
                "ActionInvoked" => {
                    if let Ok((which, key)) = body.deserialize::<(u32, String)>() {
                        if which == id {
                            return Ok(Answer::Clicked(key));
                        }
                    }
                }
                "NotificationClosed" => {
                    if let Ok((which, _)) = body.deserialize::<(u32, u32)>() {
                        if which == id {
                            return Ok(Answer::Closed);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
