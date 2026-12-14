use std::io;
use std::os::fd::OwnedFd;

use super::{Allowed, Bus, Watch};

const SERVICE: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Suspend,
    Hibernate,
    Restart,
    PowerOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Sleep,
    Shutdown,
    Idle,
}

#[derive(Debug)]
pub struct Inhibitor {
    _fd: OwnedFd,
}

#[derive(Clone, Debug)]
pub struct Logind {
    bus: Bus,
}

impl Power {
    fn method(self) -> &'static str {
        match self {
            Power::Suspend => "Suspend",
            Power::Hibernate => "Hibernate",
            Power::Restart => "Reboot",
            Power::PowerOff => "PowerOff",
        }
    }
}

impl Hold {
    fn word(self) -> &'static str {
        match self {
            Hold::Sleep => "sleep",
            Hold::Shutdown => "shutdown",
            Hold::Idle => "idle",
        }
    }
}

impl Logind {
    pub fn new(bus: &Bus) -> Logind {
        Logind { bus: bus.clone() }
    }

    pub fn can(&self, power: Power) -> io::Result<Allowed> {
        let answer: String = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            &format!("Can{}", power.method()),
            &(),
        )?;
        Ok(match answer.as_str() {
            "yes" => Allowed::Yes,
            "challenge" => Allowed::Ask,
            _ => Allowed::No,
        })
    }

    pub fn power(&self, power: Power) -> io::Result<()> {
        let bus = match self.can(power)? {
            Allowed::Ask => self.bus.asking(),
            _ => self.bus.clone(),
        };
        bus.call(SERVICE, PATH, MANAGER, power.method(), &(true,))
    }

    pub fn inhibit(&self, holds: &[Hold], who: &str, why: &str) -> io::Result<Inhibitor> {
        let what: Vec<&str> = holds.iter().map(|hold| hold.word()).collect();
        let fd: zbus::zvariant::OwnedFd = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            "Inhibit",
            &(what.join(":"), who, why, "block"),
        )?;
        Ok(Inhibitor { _fd: fd.into() })
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
