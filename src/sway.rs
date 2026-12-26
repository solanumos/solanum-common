use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::log;

mod bindings;
mod zones;

pub use bindings::{Binding, bindings, spoken};
pub use swayipc as ipc;
pub use swayipc::{Error, Event, EventType, Fallible, Input, Node, NodeType, Output, Workspace};
pub use zones::{GAP, Rect, ZONES, Zone, zone};

const PATIENCE: Duration = Duration::from_secs(5);
const INPUT_EVENT: u32 = 0x8000_0015;

fn socket() -> Fallible<UnixStream> {
    let stream = UnixStream::from(ipc::Connection::new()?);
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
}

fn received(mut socket: &UnixStream) -> Fallible<(u32, Vec<u8>)> {
    let mut magic = [0; 6];
    let mut size = [0; 4];
    let mut kind = [0; 4];
    socket.read_exact(&mut magic)?;
    socket.read_exact(&mut size)?;
    socket.read_exact(&mut kind)?;
    if magic != ipc::MAGIC {
        return Err(Error::InvalidMagic(magic));
    }
    let mut payload = vec![0; u32::from_ne_bytes(size) as usize];
    socket.read_exact(&mut payload)?;
    Ok((u32::from_ne_bytes(kind), payload))
}

fn asked(mut socket: &UnixStream, question: ipc::CommandType) -> Fallible<Value> {
    socket.write_all(&question.encode())?;
    question.decode(received(socket)?)
}

fn filled(input: &mut Value) {
    if let Some(input) = input.as_object_mut() {
        for key in ["vendor", "product"] {
            input.entry(key).or_insert(Value::from(0));
        }
    }
}

fn devices(mut listed: Value) -> Fallible<Vec<Input>> {
    listed.as_array_mut().into_iter().flatten().for_each(filled);
    Ok(serde_json::from_value(listed)?)
}

fn decoded((kind, payload): (u32, Vec<u8>)) -> Fallible<Event> {
    if kind != INPUT_EVENT {
        return Event::decode((kind, payload));
    }
    let mut said: Value = serde_json::from_slice(&payload)?;
    if let Some(input) = said.get_mut("input") {
        filled(input);
    }
    Event::decode((kind, serde_json::to_vec(&said)?))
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
        self.heard(answer)
    }

    fn heard<T>(&mut self, answer: Fallible<T>) -> Fallible<T> {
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
        let answer = asked(&self.socket, ipc::CommandType::GetInputs).and_then(devices);
        self.heard(answer)
    }

    pub fn workspaces(&mut self) -> Fallible<Vec<Workspace>> {
        self.ask(ipc::Connection::get_workspaces)
    }

    pub fn connection(&mut self) -> &mut ipc::Connection {
        &mut self.connection
    }

    pub fn events(&self, kinds: &[EventType]) -> Fallible<mpsc::Receiver<Event>> {
        let opened = socket()?;
        let listening = opened.try_clone()?;
        drop(ipc::Connection::from(opened).subscribe(kinds)?);
        listening.set_read_timeout(None)?;
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name(String::from("sway-events"))
            .spawn(move || {
                while let Ok(heard) = received(&listening) {
                    let event = match decoded(heard) {
                        Ok(event) => event,
                        Err(error) => {
                            log::journal(format_args!("an event from Sway is skipped: {error}"));
                            continue;
                        }
                    };
                    if sender.send(event).is_err() {
                        break;
                    }
                }
            })?;
        Ok(receiver)
    }
}
