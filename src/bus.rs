use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::time::Duration;

pub use zbus;
use zbus::export::futures_util::future::{Either, select};
use zbus::export::futures_util::stream::{SelectAll, StreamExt};
use zbus::export::serde::de::DeserializeOwned;
use zbus::message::Type as Kind;
use zbus::proxy::{Builder, CacheProperties, MethodFlags};
use zbus::zvariant::{DynamicType, ObjectPath, OwnedValue, Type, Value};
use zbus::{Connection, MatchRule, Message, MessageStream, Proxy};

use crate::words::t;

pub mod bluez;
pub mod dunst;
pub mod logind;
pub mod mpris;
pub mod network;
pub mod polkit;
pub mod profiles;
pub mod systemd;
pub mod upower;

pub const LIMIT: Duration = Duration::from_secs(5);
pub const ASKING: Duration = Duration::from_secs(300);
const DAEMON: &str = "org.freedesktop.DBus";
const DAEMON_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const QUEUED: usize = 256;

pub type Props = HashMap<String, OwnedValue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allowed {
    Yes,
    Ask,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    System,
    Session,
}

#[derive(Clone, Debug)]
pub struct Bus {
    connection: Connection,
    which: Which,
    limit: Duration,
    asking: bool,
}

#[derive(Clone, Debug)]
pub struct Signal {
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub message: Message,
}

pub struct Watch {
    bus: Bus,
    stream: SelectAll<MessageStream>,
}

fn failed(error: zbus::Error) -> io::Error {
    let kind = match &error {
        zbus::Error::InputOutput(error) => error.kind(),
        zbus::Error::MethodError(name, _, _) => match name.as_str() {
            "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownProperty" => io::ErrorKind::NotFound,
            "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.Timeout" => {
                io::ErrorKind::TimedOut
            }
            "org.freedesktop.DBus.Error.AccessDenied"
            | "org.freedesktop.DBus.Error.AuthFailed"
            | "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => {
                io::ErrorKind::PermissionDenied
            }
            name if name.ends_with(".NotAuthorized") || name.ends_with(".PermissionDenied") => {
                io::ErrorKind::PermissionDenied
            }
            _ => io::ErrorKind::Other,
        },
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, error.to_string())
}

pub(crate) fn unreadable(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

fn silent(service: &str) -> io::Error {
    let name = service.rsplit('.').next().unwrap_or(service);
    let name = name.trim_end_matches(|last: char| last.is_ascii_digit());
    let words = "%s didn't answer, so try again in a moment";
    io::Error::new(io::ErrorKind::TimedOut, t(words, &[&name]))
}

fn within<T>(
    limit: Duration,
    service: &str,
    work: impl Future<Output = zbus::Result<T>>,
) -> io::Result<T> {
    zbus::block_on(async {
        let work = pin!(work);
        let timer = pin!(async_io::Timer::after(limit));
        match select(work, timer).await {
            Either::Left((done, _)) => done.map_err(failed),
            Either::Right(_) => Err(silent(service)),
        }
    })
}

pub(crate) fn text(props: &Props, key: &str) -> String {
    props
        .get(key)
        .and_then(|value| <&str>::try_from(value).ok())
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn object(props: &Props, key: &str) -> String {
    props
        .get(key)
        .and_then(|value| <&ObjectPath>::try_from(value).ok())
        .map(|path| path.as_str().to_string())
        .unwrap_or_default()
}

pub(crate) fn flag(props: &Props, key: &str) -> bool {
    props
        .get(key)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

pub(crate) fn number<T>(props: &Props, key: &str) -> Option<T>
where
    T: for<'a> TryFrom<&'a OwnedValue>,
{
    props.get(key).and_then(|value| T::try_from(value).ok())
}

pub(crate) fn list<T>(props: &Props, key: &str) -> Vec<T>
where
    T: for<'a> TryFrom<Value<'a>>,
    for<'a> <T as TryFrom<Value<'a>>>::Error: Into<zbus::zvariant::Error>,
{
    props
        .get(key)
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Vec::<T>::try_from(value).ok())
        .unwrap_or_default()
}

fn signal(message: Message) -> Option<Signal> {
    if message.message_type() != Kind::Signal {
        return None;
    }
    let header = message.header();
    let named = |name: Option<&str>| name.unwrap_or_default().to_string();
    let member = named(header.member().map(|name| name.as_str()));
    let interface = named(header.interface().map(|name| name.as_str()));
    if member.is_empty()
        || (interface == DAEMON && matches!(member.as_str(), "NameAcquired" | "NameLost"))
    {
        return None;
    }
    let sender = named(header.sender().map(|name| name.as_str()));
    let path = named(header.path().map(|path| path.as_str()));
    drop(header);
    Some(Signal {
        sender,
        path,
        interface,
        member,
        message,
    })
}

pub(crate) fn rule(text: &str) -> io::Result<MatchRule<'static>> {
    MatchRule::try_from(text)
        .map(|rule| rule.to_owned())
        .map_err(failed)
}

impl Bus {
    fn open(which: Which, limit: Duration) -> io::Result<Bus> {
        let connection = within(limit, DAEMON, async {
            match which {
                Which::System => Connection::system().await,
                Which::Session => Connection::session().await,
            }
        })?;
        Ok(Bus {
            connection,
            which,
            limit,
            asking: false,
        })
    }

    pub fn system() -> io::Result<Bus> {
        Bus::open(Which::System, LIMIT)
    }

    pub fn session() -> io::Result<Bus> {
        Bus::open(Which::Session, LIMIT)
    }

    pub fn within(&self, limit: Duration) -> Bus {
        Bus {
            limit,
            ..self.clone()
        }
    }

    pub fn asking(&self) -> Bus {
        Bus {
            limit: ASKING.max(self.limit),
            asking: true,
            ..self.clone()
        }
    }

    pub fn limit(&self) -> Duration {
        self.limit
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn call<B, R>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> io::Result<R>
    where
        B: zbus::export::serde::Serialize + DynamicType,
        R: DeserializeOwned + Type,
    {
        let flags = if self.asking {
            MethodFlags::AllowInteractiveAuth.into()
        } else {
            Default::default()
        };
        let answer = within(self.limit, service, async {
            let proxy: Proxy = Builder::new(&self.connection)
                .destination(service)?
                .path(path)?
                .interface(interface)?
                .cache_properties(CacheProperties::No)
                .build()
                .await?;
            proxy.call_with_flags(method, flags, body).await
        })?;
        answer.ok_or_else(|| unreadable(format!("{interface}.{method} gave no answer")))
    }

    pub fn property<T>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        name: &str,
    ) -> io::Result<T>
    where
        T: TryFrom<OwnedValue>,
        <T as TryFrom<OwnedValue>>::Error: std::fmt::Display,
    {
        let value: OwnedValue = self.call(service, path, PROPERTIES, "Get", &(interface, name))?;
        T::try_from(value).map_err(|error| unreadable(format!("{interface}.{name}: {error}")))
    }

    pub fn properties(&self, service: &str, path: &str, interface: &str) -> io::Result<Props> {
        self.call(service, path, PROPERTIES, "GetAll", &(interface,))
    }

    pub fn set<'v>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        name: &str,
        value: impl Into<Value<'v>>,
    ) -> io::Result<()> {
        self.call(
            service,
            path,
            PROPERTIES,
            "Set",
            &(interface, name, value.into()),
        )
    }

    pub fn names(&self) -> io::Result<Vec<String>> {
        self.call(DAEMON, DAEMON_PATH, DAEMON, "ListNames", &())
    }

    pub fn has(&self, name: &str) -> io::Result<bool> {
        self.call(DAEMON, DAEMON_PATH, DAEMON, "NameHasOwner", &(name,))
    }

    pub fn watch(&self, service: &str) -> io::Result<Watch> {
        let rule = MatchRule::builder()
            .msg_type(Kind::Signal)
            .sender(service)
            .map_err(failed)?
            .build()
            .to_owned();
        self.watch_rules(&[rule])
    }

    pub(crate) fn watch_rules(&self, rules: &[MatchRule<'static>]) -> io::Result<Watch> {
        let bus = Bus::open(self.which, self.limit)?;
        let mut stream = SelectAll::new();
        for rule in rules {
            stream.push(within(
                self.limit,
                DAEMON,
                MessageStream::for_match_rule(rule.clone(), &bus.connection, Some(QUEUED)),
            )?);
        }
        Ok(Watch { bus, stream })
    }
}

impl Watch {
    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    pub fn wait(&mut self, limit: Duration) -> io::Result<Option<Signal>> {
        zbus::block_on(async {
            let mut timer = pin!(async_io::Timer::after(limit));
            loop {
                match select(self.stream.next(), timer.as_mut()).await {
                    Either::Left((Some(Ok(message)), _)) => {
                        if let Some(signal) = signal(message) {
                            return Ok(Some(signal));
                        }
                    }
                    Either::Left((Some(Err(error)), _)) => return Err(failed(error)),
                    Either::Left((None, _)) => {
                        return Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "the bus closed the connection",
                        ));
                    }
                    Either::Right(_) => return Ok(None),
                }
            }
        })
    }
}
