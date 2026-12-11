use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::events::Events;
use crate::lock::named;
use crate::paths;

pub const PKEXEC: &str = "/usr/bin/pkexec";
pub const LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
pub const FAILED: i32 = 1;
pub const REFUSED: i32 = 2;
pub const TOO_LONG: i32 = 124;
pub const DISMISSED: i32 = 126;
pub const NOT_ALLOWED: i32 = 127;
const WAITING: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    helper: String,
    verb: String,
    args: Vec<String>,
    limit: Duration,
}

fn verb_name(text: &str) -> bool {
    text.len() <= 64 && text.split('.').all(named)
}

pub fn root(helper: &str) -> Root {
    Root {
        helper: helper.to_string(),
        verb: String::new(),
        args: Vec::new(),
        limit: LIMIT + WAITING,
    }
}

impl Root {
    pub fn verb(mut self, verb: &str, args: &[&str]) -> Root {
        self.verb = verb.to_string();
        self.args = args.iter().map(|arg| arg.to_string()).collect();
        self
    }

    pub fn within(mut self, limit: Duration) -> Root {
        self.limit = limit;
        self
    }

    pub fn path(&self) -> PathBuf {
        paths::helper(&format!("{}-helper", self.helper))
    }

    pub fn run(self) -> io::Result<Events> {
        if !named(&self.helper) || !verb_name(&self.verb) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}-helper {} isn't a helper's verb", self.helper, self.verb),
            ));
        }
        let pkexec = unsafe { libc::geteuid() } != 0;
        let mut command = if pkexec {
            let mut command = Command::new(PKEXEC);
            command.arg(self.path());
            command
        } else {
            Command::new(self.path())
        };
        command.arg(&self.verb).args(&self.args);
        Events::start(command, self.limit)
    }
}
