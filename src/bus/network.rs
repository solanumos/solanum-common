use std::io;

use zbus::zvariant::OwnedObjectPath;

use super::{Bus, Watch, number, object, text};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
const MANAGER: &str = "org.freedesktop.NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const ACTIVATED: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wired,
    Wifi,
    Other(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unknown,
    Asleep,
    Off,
    Disconnecting,
    Connecting,
    Local,
    Site,
    Online,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub connection: String,
}

#[derive(Clone, Debug)]
pub struct NetworkManager {
    bus: Bus,
}

impl NetworkManager {
    pub fn new(bus: &Bus) -> NetworkManager {
        NetworkManager { bus: bus.clone() }
    }

    pub fn state(&self) -> io::Result<State> {
        let state: u32 = self.bus.property(SERVICE, PATH, MANAGER, "State")?;
        Ok(match state {
            10 => State::Asleep,
            20 => State::Off,
            30 => State::Disconnecting,
            40 => State::Connecting,
            50 => State::Local,
            60 => State::Site,
            70 => State::Online,
            _ => State::Unknown,
        })
    }

    pub fn wifi(&self) -> io::Result<bool> {
        self.bus.property(SERVICE, PATH, MANAGER, "WirelessEnabled")
    }

    pub fn set_wifi(&self, on: bool) -> io::Result<()> {
        self.bus.set(SERVICE, PATH, MANAGER, "WirelessEnabled", on)
    }

    pub fn devices(&self) -> io::Result<Vec<Device>> {
        let paths: Vec<OwnedObjectPath> =
            self.bus.call(SERVICE, PATH, MANAGER, "GetDevices", &())?;
        let mut found = Vec::new();
        for device in paths {
            let props = self.bus.properties(SERVICE, device.as_str(), DEVICE)?;
            let kind = match number::<u32>(&props, "DeviceType").unwrap_or(0) {
                1 => Kind::Wired,
                2 => Kind::Wifi,
                other => Kind::Other(other),
            };
            let active = object(&props, "ActiveConnection");
            let connection = if active.len() > 1 {
                self.bus
                    .property::<String>(SERVICE, &active, ACTIVE, "Id")
                    .unwrap_or_default()
            } else {
                String::new()
            };
            found.push(Device {
                path: device.as_str().to_string(),
                name: text(&props, "Interface"),
                kind,
                connected: number::<u32>(&props, "State") == Some(ACTIVATED),
                connection,
            });
        }
        Ok(found)
    }

    pub fn disconnect(&self, device: &Device) -> io::Result<()> {
        self.bus
            .call(SERVICE, &device.path, DEVICE, "Disconnect", &())
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
