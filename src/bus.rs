use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::time::Duration;

pub use zbus;
use zbus::export::futures_util::future::{Either, select};
use zbus::export::serde::de::DeserializeOwned;
use zbus::proxy::{Builder, CacheProperties};
use zbus::zvariant::{DynamicType, OwnedValue, Type, Value};
use zbus::{Connection, Proxy};

pub const LIMIT: Duration = Duration::from_secs(5);
const DAEMON: &str = "org.freedesktop.DBus";
const DAEMON_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub type Props = HashMap<String, OwnedValue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    System,
    Session,
}

#[derive(Clone, Debug)]
pub struct Bus {
    connection: Connection,
    limit: Duration,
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

pub(crate) fn within<T>(
    limit: Duration,
    work: impl Future<Output = zbus::Result<T>>,
) -> io::Result<T> {
    zbus::block_on(async {
        let work = pin!(work);
        let timer = pin!(async_io::Timer::after(limit));
        match select(work, timer).await {
            Either::Left((done, _)) => done.map_err(failed),
            Either::Right(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("the bus gave no answer in {} ms", limit.as_millis()),
            )),
        }
    })
}

impl Bus {
    fn open(which: Which, limit: Duration) -> io::Result<Bus> {
        let connection = within(limit, async {
            match which {
                Which::System => Connection::system().await,
                Which::Session => Connection::session().await,
            }
        })?;
        Ok(Bus { connection, limit })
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
        within(self.limit, async {
            let proxy: Proxy = Builder::new(&self.connection)
                .destination(service)?
                .path(path)?
                .interface(interface)?
                .cache_properties(CacheProperties::No)
                .build()
                .await?;
            proxy.call(method, body).await
        })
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
}
