use std::collections::HashMap;
use std::io;
use std::time::Duration;

use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use super::{Bus, Props, Watch, flag, number, object, text, unreadable};

const SERVICE: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";
const SLOW: Duration = Duration::from_secs(60);

type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub path: String,
    pub name: String,
    pub address: String,
    pub powered: bool,
    pub discovering: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub adapter: String,
    pub name: String,
    pub address: String,
    pub icon: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub battery: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct Bluez {
    bus: Bus,
}

impl Bluez {
    pub fn new(bus: &Bus) -> Bluez {
        Bluez { bus: bus.clone() }
    }

    fn objects(&self) -> io::Result<Objects> {
        self.bus
            .call(SERVICE, "/", OBJECTS, "GetManagedObjects", &())
    }

    pub fn adapters(&self) -> io::Result<Vec<Adapter>> {
        let mut found: Vec<Adapter> = self
            .objects()?
            .iter()
            .filter_map(|(path, interfaces)| {
                let props = interfaces.get(ADAPTER)?;
                Some(Adapter {
                    path: path.as_str().to_string(),
                    name: text(props, "Alias"),
                    address: text(props, "Address"),
                    powered: flag(props, "Powered"),
                    discovering: flag(props, "Discovering"),
                })
            })
            .collect();
        found.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }

    pub fn devices(&self) -> io::Result<Vec<Device>> {
        let mut found: Vec<Device> = self
            .objects()?
            .iter()
            .filter_map(|(path, interfaces)| {
                let props = interfaces.get(DEVICE)?;
                let battery = interfaces
                    .get(BATTERY)
                    .and_then(|battery| number::<u8>(battery, "Percentage"));
                Some(Device {
                    path: path.as_str().to_string(),
                    adapter: object(props, "Adapter"),
                    name: text(props, "Alias"),
                    address: text(props, "Address"),
                    icon: text(props, "Icon"),
                    paired: flag(props, "Paired"),
                    trusted: flag(props, "Trusted"),
                    connected: flag(props, "Connected"),
                    battery,
                })
            })
            .collect();
        found.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then(b.paired.cmp(&a.paired))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(found)
    }

    pub fn power(&self, adapter: &Adapter, on: bool) -> io::Result<()> {
        self.bus.set(SERVICE, &adapter.path, ADAPTER, "Powered", on)
    }

    pub fn discover(&self, adapter: &Adapter, on: bool) -> io::Result<()> {
        let method = if on {
            "StartDiscovery"
        } else {
            "StopDiscovery"
        };
        self.bus.call(SERVICE, &adapter.path, ADAPTER, method, &())
    }

    pub fn connect(&self, device: &Device) -> io::Result<()> {
        self.bus
            .within(SLOW)
            .call(SERVICE, &device.path, DEVICE, "Connect", &())
    }

    pub fn disconnect(&self, device: &Device) -> io::Result<()> {
        self.bus
            .within(SLOW)
            .call(SERVICE, &device.path, DEVICE, "Disconnect", &())
    }

    pub fn pair(&self, device: &Device) -> io::Result<()> {
        self.bus
            .within(SLOW)
            .call(SERVICE, &device.path, DEVICE, "Pair", &())
    }

    pub fn trust(&self, device: &Device, on: bool) -> io::Result<()> {
        self.bus.set(SERVICE, &device.path, DEVICE, "Trusted", on)
    }

    pub fn forget(&self, device: &Device) -> io::Result<()> {
        let path = ObjectPath::try_from(device.path.as_str())
            .map_err(|error| unreadable(format!("{}: {error}", device.path)))?;
        self.bus
            .call(SERVICE, &device.adapter, ADAPTER, "RemoveDevice", &(path,))
    }

    pub fn watch(&self) -> io::Result<Watch> {
        self.bus.watch(SERVICE)
    }
}
