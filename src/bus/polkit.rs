use std::collections::HashMap;
use std::io;

use zbus::zvariant::Value;

use super::{Allowed, Bus, unreadable};

const SERVICE: &str = "org.freedesktop.PolicyKit1";
const PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY: &str = "org.freedesktop.PolicyKit1.Authority";
const INTERACTIVE: u32 = 1;

#[derive(Clone, Debug)]
pub struct Polkit {
    bus: Bus,
}

fn started() -> io::Result<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .and_then(|field| field.parse::<u64>().ok())
        .ok_or_else(|| unreadable("/proc/self/stat has no start time"))
}

impl Polkit {
    pub fn new(bus: &Bus) -> Polkit {
        Polkit { bus: bus.clone() }
    }

    fn check_with(&self, action: &str, flags: u32) -> io::Result<Allowed> {
        let mut details: HashMap<&str, Value> = HashMap::new();
        details.insert("pid", Value::from(std::process::id()));
        details.insert("start-time", Value::from(started()?));
        details.insert("uid", Value::from(unsafe { libc::getuid() } as i32));
        let subject = ("unix-process", details);
        let none: HashMap<&str, &str> = HashMap::new();
        let bus = if flags & INTERACTIVE != 0 {
            self.bus.asking()
        } else {
            self.bus.clone()
        };
        let (yes, ask, _): (bool, bool, HashMap<String, String>) = bus.call(
            SERVICE,
            PATH,
            AUTHORITY,
            "CheckAuthorization",
            &(subject, action, none, flags, ""),
        )?;
        Ok(if yes {
            Allowed::Yes
        } else if ask {
            Allowed::Ask
        } else {
            Allowed::No
        })
    }

    pub fn check(&self, action: &str) -> io::Result<Allowed> {
        self.check_with(action, 0)
    }

    pub fn ask(&self, action: &str) -> io::Result<Allowed> {
        self.check_with(action, INTERACTIVE)
    }
}
