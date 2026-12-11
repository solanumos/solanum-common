use std::collections::HashSet;
use std::ffi::CStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::run::{Limit, Output};
use crate::words::t;

const SIMULATING: u64 = 120;
const ASKING: u64 = 20;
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
    root: PathBuf,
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

fn deb(name: &str) -> bool {
    name.starts_with('/') && name.ends_with(".deb") && !name.split('/').any(|part| part == "..")
}

fn kernel() -> String {
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut name) } != 0 {
        return String::new();
    }
    unsafe { CStr::from_ptr(name.release.as_ptr()) }
        .to_string_lossy()
        .into_owned()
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
            root: PathBuf::from("/"),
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

    pub fn root(mut self, root: &Path) -> Run {
        self.root = root.to_path_buf();
        self
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    fn here(&self) -> bool {
        self.root == Path::new("/")
    }

    fn program(&self, program: &str, args: &[String]) -> (String, Vec<String>) {
        if self.here() {
            return (program.to_string(), args.to_vec());
        }
        let mut all = vec![
            self.root.to_string_lossy().into_owned(),
            program.to_string(),
        ];
        all.extend_from_slice(args);
        (String::from("chroot"), all)
    }

    fn capture(&self, limit: Limit, program: &str, args: &[String]) -> io::Result<Output> {
        let (program, args) = self.program(program, args);
        limit.english().capture(&program, &args)
    }

    fn kept(&self, name: &str) -> bool {
        name.starts_with("solanum")
            || (self.here()
                && name
                    .strip_prefix("linux-image-")
                    .is_some_and(|release| release == kernel()))
    }

    fn essential(&self, names: &[String]) -> io::Result<Vec<String>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec![
            "-W".to_string(),
            "-f".to_string(),
            "${Package}\t${Essential}\t${Protected}\n".to_string(),
            "--".to_string(),
        ];
        args.extend(names.iter().cloned());
        let output = self.capture(Limit::secs(ASKING), "dpkg-query", &args)?;
        if output.timed_out || output.cut_short || !matches!(output.code, Some(0 | 1)) {
            return Err(io::Error::other(t(
                "dpkg-query can't say which packages the system needs",
                &[],
            )));
        }
        Ok(output
            .text()
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let name = fields.next()?;
                fields
                    .any(|field| field.trim() == "yes")
                    .then(|| name.to_string())
            })
            .collect())
    }

    pub fn protected(&self, name: &str) -> bool {
        let needed = self.essential(&[name.to_string()]);
        self.kept(name) || !needed.is_ok_and(|found| found.is_empty())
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
            let file = self.action != Action::Remove && deb(name);
            if !file && !package(name) {
                return Err(wrong(t("%s isn't a package's name", &[name])));
            }
            if file && !self.at(name).is_file() {
                return Err(wrong(t("%s isn't a package file", &[name])));
            }
        }
        Ok(())
    }

    fn known(&self) -> io::Result<()> {
        let names: Vec<&String> = self.names.iter().filter(|name| package(name)).collect();
        if names.is_empty() {
            return Ok(());
        }
        let pkgnames = [String::from("pkgnames")];
        let output = self.capture(Limit::secs(ASKING).most(MOST), "apt-cache", &pkgnames)?;
        if !output.ok() {
            return Err(io::Error::other(t(
                "apt-cache can't list the packages it knows",
                &[],
            )));
        }
        let text = output.text();
        let known: HashSet<&str> = text.lines().collect();
        match names
            .into_iter()
            .find(|name| !known.contains(name.as_str()))
        {
            Some(name) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                t("apt knows no package named %s", &[name]),
            )),
            None => Ok(()),
        }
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
        self.known()?;
        self.plan()
    }

    fn plan(&self) -> io::Result<Plan> {
        if !self.changes() {
            return Ok(Plan::default());
        }
        let mut args = vec!["-s".to_string()];
        args.extend(self.args());
        let output = self.capture(Limit::secs(SIMULATING).most(MOST), "apt-get", &args)?;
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
        let mut refused: Vec<String> = plan
            .remove
            .iter()
            .filter(|name| self.kept(name))
            .cloned()
            .collect();
        for name in self.essential(&plan.remove)? {
            if !refused.contains(&name) {
                refused.push(name);
            }
        }
        refused.sort();
        plan.refused = refused;
        Ok(plan)
    }
}
