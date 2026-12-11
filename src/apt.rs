use std::io;

use crate::run::Limit;
use crate::words::t;

const SIMULATING: u64 = 120;
const MOST: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Update,
    Install,
    Reinstall,
    Remove,
    Upgrade,
    Autoremove,
    Clean,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    action: Action,
    names: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub install: Vec<String>,
    pub upgrade: Vec<String>,
    pub remove: Vec<String>,
    pub refused: Vec<String>,
}

fn package(name: &str) -> bool {
    let mut letters = name.bytes();
    let first = letters
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    first
        && name.len() <= 100
        && letters.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'+' | b'.' | b'-')
        })
}

impl Default for Run {
    fn default() -> Run {
        Run::new()
    }
}

impl Run {
    pub fn new() -> Run {
        Run {
            action: Action::Update,
            names: Vec::new(),
        }
    }

    fn doing(mut self, action: Action, names: &[&str]) -> Run {
        self.action = action;
        self.names = names.iter().map(|name| name.to_string()).collect();
        self
    }

    pub fn update(self) -> Run {
        self.doing(Action::Update, &[])
    }

    pub fn install(self, names: &[&str]) -> Run {
        self.doing(Action::Install, names)
    }

    pub fn reinstall(self, names: &[&str]) -> Run {
        self.doing(Action::Reinstall, names)
    }

    pub fn remove(self, names: &[&str]) -> Run {
        self.doing(Action::Remove, names)
    }

    pub fn upgrade(self) -> Run {
        self.doing(Action::Upgrade, &[])
    }

    pub fn autoremove(self) -> Run {
        self.doing(Action::Autoremove, &[])
    }

    pub fn clean(self) -> Run {
        self.doing(Action::Clean, &[])
    }

    fn named(&self) -> bool {
        matches!(
            self.action,
            Action::Install | Action::Reinstall | Action::Remove
        )
    }

    fn checked(&self) -> io::Result<()> {
        let wrong = |text: String| io::Error::new(io::ErrorKind::InvalidInput, text);
        if self.named() && self.names.is_empty() {
            return Err(wrong(t("Name at least one package", &[])));
        }
        for name in &self.names {
            if !package(name) {
                return Err(wrong(t("%s isn't a package's name", &[name])));
            }
        }
        Ok(())
    }

    fn args(&self) -> Vec<String> {
        let mut args: Vec<String> = match self.action {
            Action::Update => vec!["update".into()],
            Action::Install => vec!["install".into()],
            Action::Reinstall => vec!["install".into(), "--reinstall".into()],
            Action::Remove => vec!["remove".into()],
            Action::Upgrade => vec!["full-upgrade".into()],
            Action::Autoremove => vec!["autoremove".into()],
            Action::Clean => vec!["clean".into()],
        };
        if self.named() {
            args.push("--".into());
            args.extend(self.names.iter().cloned());
        }
        args
    }

    fn changes(&self) -> bool {
        !matches!(self.action, Action::Update | Action::Clean)
    }

    pub fn simulate(&self) -> io::Result<Plan> {
        self.checked()?;
        self.plan()
    }

    fn plan(&self) -> io::Result<Plan> {
        if !self.changes() {
            return Ok(Plan::default());
        }
        let mut args = vec!["-s".to_string()];
        args.extend(self.args());
        let output = Limit::secs(SIMULATING)
            .most(MOST)
            .english()
            .capture("apt-get", &args)?;
        if output.timed_out {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                t("apt-get took longer than two minutes to plan", &[]),
            ));
        }
        if output.cut_short {
            return Err(io::Error::other(t(
                "apt-get's plan is longer than can be read",
                &[],
            )));
        }
        if !output.ok() {
            let errors = output.errors();
            let said = errors
                .lines()
                .rev()
                .find(|line| line.starts_with("E:"))
                .map_or_else(|| errors.trim().to_string(), |line| line.trim().to_string());
            return Err(io::Error::other(said));
        }
        let mut plan = Plan::default();
        for line in output.text().lines() {
            let mut words = line.split_whitespace();
            let (Some(what), Some(name)) = (words.next(), words.next()) else {
                continue;
            };
            let name = name
                .split_once(':')
                .map_or(name, |(bare, _)| bare)
                .to_string();
            match what {
                "Inst" if words.next().is_some_and(|word| word.starts_with('[')) => {
                    plan.upgrade.push(name)
                }
                "Inst" => plan.install.push(name),
                "Remv" | "Purg" if !plan.remove.contains(&name) => plan.remove.push(name),
                _ => {}
            }
        }
        Ok(plan)
    }
}
