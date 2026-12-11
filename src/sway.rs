use std::sync::mpsc;
use std::thread;

mod bindings;
mod zones;

pub use bindings::{Binding, bindings};
pub use swayipc as ipc;
pub use swayipc::{Error, Event, EventType, Fallible, Input, Node, NodeType, Output, Workspace};
pub use zones::{GAP, Rect, ZONES, Zone, zone};

pub struct Sway {
    connection: ipc::Connection,
}

impl Sway {
    pub fn connect() -> Fallible<Sway> {
        Ok(Sway {
            connection: ipc::Connection::new()?,
        })
    }

    pub fn run(&mut self, command: &str) -> Fallible<()> {
        for outcome in self.connection.run_command(command)? {
            outcome?;
        }
        Ok(())
    }

    pub fn tree(&mut self) -> Fallible<Node> {
        self.connection.get_tree()
    }

    pub fn outputs(&mut self) -> Fallible<Vec<Output>> {
        self.connection.get_outputs()
    }

    pub fn inputs(&mut self) -> Fallible<Vec<Input>> {
        self.connection.get_inputs()
    }

    pub fn workspaces(&mut self) -> Fallible<Vec<Workspace>> {
        self.connection.get_workspaces()
    }

    pub fn connection(&mut self) -> &mut ipc::Connection {
        &mut self.connection
    }

    pub fn events(&self, kinds: &[EventType]) -> Fallible<mpsc::Receiver<Event>> {
        let stream = ipc::Connection::new()?.subscribe(kinds)?;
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
