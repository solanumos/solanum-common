use std::io;
use std::time::Duration;

use zbus::zvariant::OwnedObjectPath;

use super::{Bus, Props, Watch, flag, number, text};

const SERVICE: &str = "org.freedesktop.UPower";
const PATH: &str = "/org/freedesktop/UPower";
const UPOWER: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const BATTERY: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Unknown,
    Charging,
    Discharging,
    Empty,
    Full,
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History {
    Charge,
    Rate,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    pub path: String,
    pub model: String,
    pub percent: f64,
    pub charge: Charge,
    pub until_empty: Option<Duration>,
    pub until_full: Option<Duration>,
    pub health: Option<f64>,
    pub energy: f64,
    pub energy_full: f64,
    pub energy_full_design: f64,
    pub cycles: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: u64,
    pub value: f64,
}

#[derive(Clone, Debug)]
pub struct Upower {
    bus: Bus,
}

fn seconds(props: &Props, key: &str) -> Option<Duration> {
    number::<i64>(props, key)
        .and_then(|value| u64::try_from(value).ok())
        .filter(|value| *value > 0)
        .map(Duration::from_secs)
}

fn battery(path: &str, props: &Props) -> Battery {
    let charge = match number::<u32>(props, "State").unwrap_or(0) {
        1 => Charge::Charging,
        2 | 6 => Charge::Discharging,
        3 => Charge::Empty,
        4 => Charge::Full,
        5 => Charge::Held,
        _ => Charge::Unknown,
    };
    let energy = |key| number::<f64>(props, key).unwrap_or(0.0);
    Battery {
        path: path.to_string(),
        model: text(props, "Model"),
        percent: energy("Percentage").clamp(0.0, 100.0),
        charge,
        until_empty: seconds(props, "TimeToEmpty"),
        until_full: seconds(props, "TimeToFull"),
        health: number::<f64>(props, "Capacity").filter(|value| *value > 0.0),
        energy: energy("Energy"),
        energy_full: energy("EnergyFull"),
        energy_full_design: energy("EnergyFullDesign"),
        cycles: number::<i32>(props, "ChargeCycles").and_then(|value| u32::try_from(value).ok()),
    }
}

impl Upower {
    pub fn new(bus: &Bus) -> Upower {
        Upower { bus: bus.clone() }
    }

    pub fn on_battery(&self) -> io::Result<bool> {
        self.bus.property(SERVICE, PATH, UPOWER, "OnBattery")
    }

    pub fn display(&self) -> io::Result<Option<Battery>> {
        let props = self.bus.properties(SERVICE, DISPLAY, DEVICE)?;
        let present = flag(&props, "IsPresent");
        let kind = number::<u32>(&props, "Type").unwrap_or(0);
        Ok((present && kind == BATTERY).then(|| battery(DISPLAY, &props)))
    }

    pub fn batteries(&self) -> io::Result<Vec<Battery>> {
        let paths: Vec<OwnedObjectPath> =
            self.bus
                .call(SERVICE, PATH, UPOWER, "EnumerateDevices", &())?;
        let mut found = Vec::new();
        for path in paths {
            let props = self.bus.properties(SERVICE, path.as_str(), DEVICE)?;
            let kind = number::<u32>(&props, "Type").unwrap_or(0);
            if kind == BATTERY && flag(&props, "PowerSupply") && flag(&props, "IsPresent") {
                found.push(battery(path.as_str(), &props));
            }
        }
        Ok(found)
    }

    pub fn history(
        &self,
        battery: &Battery,
        history: History,
        span: Duration,
        points: u32,
    ) -> io::Result<Vec<Sample>> {
        let kind = match history {
            History::Charge => "charge",
            History::Rate => "rate",
        };
        let span = u32::try_from(span.as_secs()).unwrap_or(u32::MAX);
        let samples: Vec<(u32, f64, u32)> = self.bus.call(
            SERVICE,
            &battery.path,
            DEVICE,
            "GetHistory",
            &(kind, span, points),
        )?;
        let mut samples: Vec<Sample> = samples
            .into_iter()
            .map(|(at, value, _)| Sample {
                at: u64::from(at),
                value,
            })
            .collect();
        samples.sort_by_key(|sample| sample.at);
        Ok(samples)
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
