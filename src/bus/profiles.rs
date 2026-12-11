use std::collections::HashMap;
use std::io;

use zbus::zvariant::OwnedValue;

use super::{Bus, Watch, text};

const PLACES: [(&str, &str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
    ),
    (
        "net.hadess.PowerProfiles",
        "/net/hadess/PowerProfiles",
        "net.hadess.PowerProfiles",
    ),
];

#[derive(Clone, Debug)]
pub struct Profiles {
    bus: Bus,
}

impl Profiles {
    pub fn new(bus: &Bus) -> Profiles {
        Profiles { bus: bus.clone() }
    }

    fn place(&self) -> io::Result<(&'static str, &'static str, &'static str)> {
        let mut last = None;
        for place @ (service, _, _) in PLACES {
            match self.bus.has(service) {
                Ok(true) => return Ok(place),
                Ok(false) => {}
                Err(error) => last = Some(error),
            }
        }
        let activatable: Vec<String> = self.bus.call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ListActivatableNames",
            &(),
        )?;
        PLACES
            .into_iter()
            .find(|(service, _, _)| activatable.iter().any(|name| name == service))
            .ok_or_else(|| {
                last.unwrap_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "power-profiles-daemon isn't on the bus",
                    )
                })
            })
    }

    pub fn list(&self) -> io::Result<Vec<String>> {
        let (service, path, interface) = self.place()?;
        let profiles: Vec<HashMap<String, OwnedValue>> =
            self.bus.property(service, path, interface, "Profiles")?;
        Ok(profiles
            .iter()
            .map(|profile| text(profile, "Profile"))
            .filter(|name| !name.is_empty())
            .collect())
    }

    pub fn active(&self) -> io::Result<String> {
        let (service, path, interface) = self.place()?;
        self.bus.property(service, path, interface, "ActiveProfile")
    }

    pub fn set(&self, profile: &str) -> io::Result<()> {
        let (service, path, interface) = self.place()?;
        self.bus
            .set(service, path, interface, "ActiveProfile", profile)
    }

    pub fn degraded(&self) -> io::Result<Option<String>> {
        let (service, path, interface) = self.place()?;
        let why: String = self
            .bus
            .property(service, path, interface, "PerformanceDegraded")?;
        Ok((!why.is_empty()).then_some(why))
    }

    pub fn watch(&self) -> io::Result<Watch> {
        let (service, _, _) = self.place()?;
        self.bus.watch(service)
    }
}
