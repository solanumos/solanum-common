use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

mod bindings;
mod zones;

pub use bindings::{Binding, bindings};
pub use swayipc as ipc;
pub use swayipc::{Error, Event, EventType, Fallible, Input, Node, NodeType, Output, Workspace};
pub use zones::{GAP, Rect, ZONES, Zone, zone};

const PATIENCE: Duration = Duration::from_secs(5);

fn socket() -> Fallible<UnixStream> {
    let stream = UnixStream::from(ipc::Connection::new()?);
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
}

pub struct Sway {
    connection: ipc::Connection,
    socket: UnixStream,
}

impl Sway {
    pub fn connect() -> Fallible<Sway> {
        let stream = socket()?;
        Ok(Sway {
            socket: stream.try_clone()?,
            connection: ipc::Connection::from(stream),
        })
    }

    fn ask<T>(
        &mut self,
        question: impl FnOnce(&mut ipc::Connection) -> Fallible<T>,
    ) -> Fallible<T> {
        let answer = question(&mut self.connection);
        if let Err(Error::Io(_) | Error::InvalidMagic(_) | Error::InvalidCommandType(..)) = answer {
            let _ = self.socket.shutdown(Shutdown::Both);
            if let Ok(fresh) = Sway::connect() {
                *self = fresh;
            }
        }
        answer
    }

    pub fn run(&mut self, command: &str) -> Fallible<()> {
        for outcome in self.ask(|connection| connection.run_command(command))? {
            outcome?;
        }
        Ok(())
    }

    pub fn tree(&mut self) -> Fallible<Node> {
        self.ask(ipc::Connection::get_tree)
    }

    pub fn outputs(&mut self) -> Fallible<Vec<Output>> {
        self.ask(ipc::Connection::get_outputs)
    }

    pub fn inputs(&mut self) -> Fallible<Vec<Input>> {
        self.ask(ipc::Connection::get_inputs)
    }

    pub fn workspaces(&mut self) -> Fallible<Vec<Workspace>> {
        self.ask(ipc::Connection::get_workspaces)
    }

    pub fn connection(&mut self) -> &mut ipc::Connection {
        &mut self.connection
    }

    pub fn events(&self, kinds: &[EventType]) -> Fallible<mpsc::Receiver<Event>> {
        let opened = socket()?;
        let waiting = opened.try_clone()?;
        let stream = ipc::Connection::from(opened).subscribe(kinds)?;
        waiting.set_read_timeout(None)?;
        drop(waiting);
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name(String::from("sway-events"))
            .spawn(move || {
                for event in stream {
                    let Ok(event) = event else {
                        break;
                    };
                    if sender.send(event).is_err() {
                        break;
                    }
                }
            })?;
        Ok(receiver)
    }
}
