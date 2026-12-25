use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use super::{Bus, Props, Watch, number, object, rule, text, unreadable};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
const MANAGER: &str = "org.freedesktop.NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SAVED: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const PRIVACY: u32 = 0x1;
const PSK: u32 = 0x100;
const ENTERPRISE: u32 = 0x200;
const SAE: u32 = 0x400;
const OWE: u32 = 0x800;
const ACTIVATED: u32 = 100;
const JOINED: u32 = 2;
const LEFT: u32 = 4;
const NO_SECRETS: u32 = 9;
const LOGIN_FAILED: u32 = 10;
const JOINING: Duration = Duration::from_secs(90);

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    Password,
    Wpa3,
    Enterprise,
    Old,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub connection: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub path: String,
    pub ssid: String,
    pub strength: u8,
    pub lock: Lock,
    pub frequency: u32,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub path: String,
    pub id: String,
    pub uuid: String,
    pub kind: String,
    pub ssid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    pub saved: String,
    pub active: String,
}

#[derive(Clone, Debug)]
pub struct NetworkManager {
    bus: Bus,
}

fn path(text: &str) -> io::Result<ObjectPath<'_>> {
    ObjectPath::try_from(text).map_err(|error| unreadable(format!("{text}: {error}")))
}

fn fits(password: &str) -> bool {
    let hex = password.bytes().all(|byte| byte.is_ascii_hexdigit());
    matches!(password.len(), 8..=63) || (password.len() == 64 && hex)
}

fn lock(props: &Props) -> Lock {
    let flags = number::<u32>(props, "Flags").unwrap_or(0);
    let wpa = number::<u32>(props, "WpaFlags").unwrap_or(0);
    let rsn = number::<u32>(props, "RsnFlags").unwrap_or(0);
    let both = wpa | rsn;
    if both & ENTERPRISE != 0 {
        Lock::Enterprise
    } else if both & PSK != 0 {
        Lock::Password
    } else if both & SAE != 0 {
        Lock::Wpa3
    } else if both & OWE != 0 || (both == 0 && flags & PRIVACY == 0) {
        Lock::Open
    } else {
        Lock::Old
    }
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

    pub fn networks(&self, device: &Device) -> io::Result<Vec<Network>> {
        let points: Vec<OwnedObjectPath> =
            self.bus
                .call(SERVICE, &device.path, WIRELESS, "GetAllAccessPoints", &())?;
        let current: Option<OwnedObjectPath> = self
            .bus
            .property(SERVICE, &device.path, WIRELESS, "ActiveAccessPoint")
            .ok();
        let mut found: Vec<Network> = Vec::new();
        for point in points {
            let Ok(props) = self.bus.properties(SERVICE, point.as_str(), POINT) else {
                continue;
            };
            let ssid = props
                .get("Ssid")
                .and_then(|value| value.try_clone().ok())
                .and_then(|value| Vec::<u8>::try_from(value).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            if ssid.is_empty() {
                continue;
            }
            let network = Network {
                path: point.as_str().to_string(),
                ssid,
                strength: number::<u8>(&props, "Strength").unwrap_or(0),
                lock: lock(&props),
                frequency: number::<u32>(&props, "Frequency").unwrap_or(0),
                active: current.as_ref() == Some(&point),
            };
            match found.iter_mut().find(|seen| seen.ssid == network.ssid) {
                Some(seen) => {
                    if network.active || (!seen.active && network.strength > seen.strength) {
                        *seen = network;
                    }
                }
                None => found.push(network),
            }
        }
        found.sort_by(|a, b| {
            b.active
                .cmp(&a.active)
                .then(b.strength.cmp(&a.strength))
                .then(a.ssid.cmp(&b.ssid))
        });
        Ok(found)
    }

    pub fn scan(&self, device: &Device) -> io::Result<()> {
        let options: HashMap<&str, Value> = HashMap::new();
        self.bus
            .call(SERVICE, &device.path, WIRELESS, "RequestScan", &(options,))
    }

    pub fn saved(&self) -> io::Result<Vec<Saved>> {
        let paths: Vec<OwnedObjectPath> =
            self.bus
                .call(SERVICE, SETTINGS_PATH, SETTINGS, "ListConnections", &())?;
        let mut found = Vec::new();
        for saved in paths {
            let Ok(settings) = self
                .bus
                .call::<_, HashMap<String, HashMap<String, OwnedValue>>>(
                    SERVICE,
                    saved.as_str(),
                    SAVED,
                    "GetSettings",
                    &(),
                )
            else {
                continue;
            };
            let empty = HashMap::new();
            let connection = settings.get("connection").unwrap_or(&empty);
            let ssid = settings
                .get("802-11-wireless")
                .and_then(|wireless| wireless.get("ssid"))
                .and_then(|value| value.try_clone().ok())
                .and_then(|value| Vec::<u8>::try_from(value).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            found.push(Saved {
                path: saved.as_str().to_string(),
                id: text(connection, "id"),
                uuid: text(connection, "uuid"),
                kind: text(connection, "type"),
                ssid,
            });
        }
        Ok(found)
    }

    pub fn connect(&self, saved: &Saved, device: &Device) -> io::Result<()> {
        let _: OwnedObjectPath = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            "ActivateConnection",
            &(path(&saved.path)?, path(&device.path)?, path("/")?),
        )?;
        Ok(())
    }

    pub fn join(
        &self,
        device: &Device,
        network: &Network,
        password: Option<&str>,
    ) -> io::Result<Joined> {
        let mut settings: HashMap<&str, HashMap<&str, Value>> = HashMap::new();
        let management = match network.lock {
            Lock::Open => None,
            Lock::Password => Some("wpa-psk"),
            Lock::Wpa3 => Some("sae"),
            Lock::Enterprise | Lock::Old => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("{} needs more than a password", network.ssid),
                ));
            }
        };
        if let Some(management) = management {
            let password = password.filter(|text| !text.is_empty()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} needs a password", network.ssid),
                )
            })?;
            if network.lock == Lock::Password && !fits(password) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A Wi-Fi password has 8 to 63 characters, so this one isn't right",
                ));
            }
            let mut security = HashMap::new();
            security.insert("key-mgmt", Value::from(management));
            security.insert("psk", Value::from(password));
            settings.insert("802-11-wireless-security", security);
        }
        let mut watch = self.bus.watch_rules(&[rule(&format!(
            "type='signal',sender='{SERVICE}',interface='{ACTIVE}',member='StateChanged'"
        ))?])?;
        let (saved, active): (OwnedObjectPath, OwnedObjectPath) = self.bus.call(
            SERVICE,
            PATH,
            MANAGER,
            "AddAndActivateConnection",
            &(settings, path(&device.path)?, path(&network.path)?),
        )?;
        let joined = Joined {
            saved: saved.as_str().to_string(),
            active: active.as_str().to_string(),
        };
        match self.joining(&mut watch, &joined, network) {
            Ok(()) => Ok(joined),
            Err(error) => {
                self.bus
                    .call::<_, ()>(SERVICE, &joined.saved, SAVED, "Delete", &())?;
                Err(error)
            }
        }
    }

    fn joining(&self, watch: &mut Watch, joined: &Joined, network: &Network) -> io::Result<()> {
        let mut state: u32 = self
            .bus
            .property(SERVICE, &joined.active, ACTIVE, "State")
            .unwrap_or(0);
        let mut reason = 0;
        let end = Instant::now() + JOINING.max(self.bus.limit());
        while state != JOINED && state != LEFT {
            let left = end.saturating_duration_since(Instant::now());
            let Some(signal) = watch.wait(left)? else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} didn't answer in time", network.ssid),
                ));
            };
            if signal.path == joined.active {
                (state, reason) = signal.message.body().deserialize().map_err(unreadable)?;
            }
        }
        if state == JOINED {
            return Ok(());
        }
        if reason == NO_SECRETS || reason == LOGIN_FAILED {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "The password for {} is wrong, so the network wasn't saved",
                    network.ssid
                ),
            ));
        }
        Err(io::Error::other(format!("Couldn't join {}", network.ssid)))
    }

    pub fn disconnect(&self, device: &Device) -> io::Result<()> {
        self.bus
            .call(SERVICE, &device.path, DEVICE, "Disconnect", &())
    }

    pub fn forget(&self, saved: &Saved) -> io::Result<()> {
        self.bus.call(SERVICE, &saved.path, SAVED, "Delete", &())
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
