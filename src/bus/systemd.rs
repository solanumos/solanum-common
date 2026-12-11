use std::io;
use std::time::{Duration, Instant};

use zbus::zvariant::OwnedObjectPath;

use super::{Bus, list, rule, text};

const SERVICE: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const PATIENCE: Duration = Duration::from_secs(120);

type Listed = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub description: String,
    pub loaded: String,
    pub active: String,
    pub sub: String,
    pub enabled: String,
    pub wants: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Systemd {
    bus: Bus,
}

impl Unit {
    pub fn running(&self) -> bool {
        self.active == "active" || self.active == "reloading"
    }

    pub fn failed(&self) -> bool {
        self.active == "failed"
    }
}

impl Systemd {
    pub fn new(bus: &Bus) -> Systemd {
        Systemd { bus: bus.clone() }
    }

    pub fn unit(&self, name: &str) -> io::Result<Unit> {
        let path: OwnedObjectPath = self
            .bus
            .call(SERVICE, PATH, MANAGER, "LoadUnit", &(name,))?;
        let props = self.bus.properties(SERVICE, path.as_str(), UNIT)?;
        Ok(Unit {
            name: text(&props, "Id"),
            description: text(&props, "Description"),
            loaded: text(&props, "LoadState"),
            active: text(&props, "ActiveState"),
            sub: text(&props, "SubState"),
            enabled: text(&props, "UnitFileState"),
            wants: list::<String>(&props, "Wants"),
        })
    }

    pub fn failed(&self) -> io::Result<Vec<String>> {
        let units: Vec<Listed> = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            "ListUnitsFiltered",
            &(vec!["failed"],),
        )?;
        let mut names: Vec<String> = units.into_iter().map(|unit| unit.0).collect();
        names.sort();
        Ok(names)
    }

    fn job(&self, method: &str, name: &str) -> io::Result<()> {
        let mut watch = self.bus.watch_rules(&[rule(&format!(
            "type='signal',sender='{SERVICE}',interface='{MANAGER}',member='JobRemoved'"
        ))?])?;
        let _: () = watch.bus.call(SERVICE, PATH, MANAGER, "Subscribe", &())?;
        let job: OwnedObjectPath =
            self.bus
                .call(SERVICE, PATH, MANAGER, method, &(name, "replace"))?;
        let end = Instant::now() + PATIENCE.max(self.bus.limit());
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(signal) = watch.wait(left)? else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{name} took longer than {} s", PATIENCE.as_secs()),
                ));
            };
            let body = signal.message.body();
            let Ok((_, removed, _, result)) =
                body.deserialize::<(u32, OwnedObjectPath, String, String)>()
            else {
                continue;
            };
            if removed != job {
                continue;
            }
            return match result.as_str() {
                "done" | "skipped" => Ok(()),
                other => Err(io::Error::other(format!("{name}: {other}"))),
            };
        }
    }

    pub fn start(&self, name: &str) -> io::Result<()> {
        self.job("StartUnit", name)
    }

    pub fn stop(&self, name: &str) -> io::Result<()> {
        self.job("StopUnit", name)
    }

    pub fn restart(&self, name: &str) -> io::Result<()> {
        self.job("RestartUnit", name)
    }

    pub fn enable(&self, names: &[&str]) -> io::Result<()> {
        let _: (bool, Vec<(String, String, String)>) = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            "EnableUnitFiles",
            &(names, false, false),
        )?;
        self.reload()
    }

    pub fn disable(&self, names: &[&str]) -> io::Result<()> {
        let _: Vec<(String, String, String)> =
            self.bus
                .call(SERVICE, PATH, MANAGER, "DisableUnitFiles", &(names, false))?;
        self.reload()
    }

    pub fn reload(&self) -> io::Result<()> {
        self.bus
            .within(PATIENCE)
            .call(SERVICE, PATH, MANAGER, "Reload", &())
    }
}
