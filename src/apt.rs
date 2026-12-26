use std::collections::HashSet;
use std::ffi::CStr;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::events::{self, Ending, Event, Hold, Kind, Lines};
use crate::lock;
use crate::privilege::{FAILED, REFUSED};
use crate::run::{Limit, Output, Watcher};
use crate::steady::Steady;
use crate::words::t;

pub const LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
const WAITING: Duration = Duration::from_secs(10 * 60);
const PAUSE: Duration = Duration::from_secs(2);
const FINISHING: Duration = Duration::from_secs(30 * 60);
const SIMULATING: u64 = 120;
const ASKING: u64 = 20;
const MOST: usize = 16 * 1024 * 1024;
const LONGEST: u64 = 256 * 1024 * 1024;
const FETCH: &str = "Failed to fetch ";
const PARTLY: [&str; 2] = [
    "W: Failed to fetch",
    "W: Some index files failed to download",
];
const LEFT_OUT: &str = "needrestart is suspended";
const IMAGES: [&str; 2] = [
    "Processing triggers for dracut ",
    "Processing triggers for initramfs-tools ",
];
const UPDATES: &str = "var/lib/dpkg/updates";
const STATUS: &str = "var/lib/dpkg/status";
const LOCKS: [&str; 4] = [
    "var/lib/dpkg/lock-frontend",
    "var/lib/dpkg/lock",
    "var/lib/apt/lists/lock",
    "var/cache/apt/archives/lock",
];
const OPTIONS: [&str; 9] = [
    "-y",
    "-o",
    "Dpkg::Use-Pty=0",
    "-o",
    "DPkg::Lock::Timeout=600",
    "-o",
    "Dpkg::Options::=--force-confdef",
    "-o",
    "Dpkg::Options::=--force-confold",
];
const QUIET: [(&str, &str); 4] = [
    ("DEBIAN_FRONTEND", "noninteractive"),
    ("NEEDRESTART_MODE", "a"),
    ("NEEDRESTART_SUSPEND", "1"),
    ("APT_LISTCHANGES_FRONTEND", "none"),
];
const HALF: [&str; 5] = [
    "half-installed",
    "unpacked",
    "half-configured",
    "triggers-awaited",
    "triggers-pending",
];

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
    limit: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub install: Vec<String>,
    pub upgrade: Vec<String>,
    pub remove: Vec<String>,
    pub refused: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Downloading,
    Unpacking,
    SettingUp,
    Removing,
}

#[derive(Default)]
struct Progress {
    step: Option<Step>,
    done: u64,
    last: String,
}

struct Heard<'a> {
    lines: [Lines; 3],
    progress: Progress,
    errors: Vec<String>,
    each: &'a mut dyn FnMut(Event),
    stopped: &'a dyn Fn() -> bool,
    hold: Option<Hold>,
    told: bool,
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

fn listed(names: &[String]) -> String {
    names.join(", ")
}

fn unfetched(line: &str) -> Option<String> {
    let (from, reason) = line
        .strip_prefix("E: ")?
        .strip_prefix(FETCH)?
        .split_once("  ")?;
    let file = from.rsplit('/').next().unwrap_or(from);
    Some(t("%s couldn't be downloaded: %s", &[&file, &reason.trim()]))
}

fn partly(ending: &Ending) -> bool {
    let mut lines = ending.errors.lines();
    lines.any(|line| PARTLY.iter().any(|start| line.starts_with(start)))
}

fn ending(code: i32) -> Ending {
    Ending {
        code: Some(code),
        ..Ending::default()
    }
}

fn stopped() -> Ending {
    Ending {
        stopped: true,
        ..Ending::default()
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        if self.name.is_empty() {
            return formatter.write_str(&t("another program", &[]));
        }
        write!(formatter, "{} (process {})", self.name, self.pid)
    }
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
            limit: LIMIT,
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

    pub fn within(mut self, limit: Duration) -> Run {
        self.limit = limit;
        self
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

    pub fn holder(&self) -> Option<Holder> {
        LOCKS.iter().find_map(|path| {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(self.at(path))
                .ok()?;
            let pid = u32::try_from(lock::owner(&file).ok()??).unwrap_or(0);
            let name = fs::read_to_string(format!("/proc/{pid}/comm"))
                .map(|name| name.trim().to_string())
                .unwrap_or_default();
            Some(Holder { pid, name })
        })
    }

    pub fn interrupted(&self) -> bool {
        if self.holder().is_some() {
            return false;
        }
        let journal = fs::read_dir(self.at(UPDATES)).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
            })
        });
        journal || !self.half().is_empty()
    }

    fn half(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let Ok(text) = crate::fs::read_text(&self.at(STATUS), LONGEST) else {
            return found;
        };
        let mut name = "";
        for line in text.lines() {
            if line.is_empty() {
                name = "";
            } else if let Some(package) = line.strip_prefix("Package:") {
                name = package.trim();
            } else if let Some(status) = line.strip_prefix("Status:") {
                let words: Vec<&str> = status.split_whitespace().collect();
                let half = words.get(1) == Some(&"reinstreq")
                    || words.get(2).is_some_and(|state| HALF.contains(state));
                if half && !name.is_empty() && !found.iter().any(|known| known == name) {
                    found.push(name.to_string());
                }
            }
        }
        found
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

    fn starting(&self) -> String {
        let names = listed(&self.names);
        match self.action {
            Action::Update => t("Refreshing the list of packages", &[]),
            Action::Install => t("Installing %s", &[&names]),
            Action::Reinstall => t("Reinstalling %s", &[&names]),
            Action::Remove => t("Removing %s", &[&names]),
            Action::Upgrade => t("Updating every package", &[]),
            Action::Autoremove => t("Removing packages nothing needs", &[]),
            Action::Clean => t("Emptying apt's cache", &[]),
        }
    }

    fn finished(&self) -> String {
        let names = listed(&self.names);
        match self.action {
            Action::Update => t("The list of packages is fresh", &[]),
            Action::Install => t("%s is installed", &[&names]),
            Action::Reinstall => t("%s is reinstalled", &[&names]),
            Action::Remove => t("%s is removed", &[&names]),
            Action::Upgrade => t("Every package is up to date", &[]),
            Action::Autoremove => t("Packages nothing needs are removed", &[]),
            Action::Clean => t("apt's cache is empty", &[]),
        }
    }

    pub fn run(
        self,
        mut each: impl FnMut(Event),
        stopped: impl Fn() -> bool,
    ) -> Result<(), Ending> {
        let each: &mut dyn FnMut(Event) = &mut each;
        if let Err(error) = self.checked().and_then(|()| self.known()) {
            each(Event::new(Kind::Fail, &error.to_string()));
            return Err(ending(REFUSED));
        }
        self.free(each, &stopped)?;
        let _steady = self.changes().then(|| Steady::new(&self.starting()));
        if self.changes() && self.interrupted() {
            self.finish(each);
        }
        if stopped() {
            each(Event::new(Kind::Skip, &t("Stopped, nothing changed", &[])));
            return Err(self::stopped());
        }
        if self.changes() {
            let asked = matches!(self.action, Action::Install | Action::Reinstall);
            match self.plan() {
                Err(error) => {
                    each(Event::new(
                        Kind::Fail,
                        &t("apt-get can't plan this: %s", &[&error.to_string()]),
                    ));
                    return Err(ending(FAILED));
                }
                Ok(plan) if !plan.refused.is_empty() => {
                    each(Event::new(
                        Kind::Fail,
                        &t(
                            "This would remove %s, which the system needs, so nothing changed",
                            &[&listed(&plan.refused)],
                        ),
                    ));
                    return Err(ending(REFUSED));
                }
                Ok(plan)
                    if !asked
                        && plan.install.is_empty()
                        && plan.upgrade.is_empty()
                        && plan.remove.is_empty() =>
                {
                    each(Event::new(Kind::Ok, &t("Nothing needs changing", &[])));
                    return Ok(());
                }
                Ok(_) => {}
            }
        }
        each(Event::new(Kind::Busy, &self.starting()));
        let ending = self.apt(each, &stopped);
        if !ending.ok() {
            return Err(ending);
        }
        if self.action == Action::Update && partly(&ending) {
            let partly =
                "Some lists of packages can't be fetched, so this uses the ones from before";
            each(Event::new(Kind::Warn, &t(partly, &[])));
            return Ok(());
        }
        each(Event::progress(&self.finished(), 100, 100));
        each(Event::new(Kind::Ok, &self.finished()));
        Ok(())
    }

    fn free(&self, each: &mut dyn FnMut(Event), stopped: &dyn Fn() -> bool) -> Result<(), Ending> {
        let started = Instant::now();
        let mut said = false;
        while let Some(holder) = self.holder() {
            if !said {
                said = true;
                each(Event::new(
                    Kind::Busy,
                    &t("Waiting for %s to finish", &[&holder]),
                ));
            }
            if stopped() {
                each(Event::new(Kind::Skip, &t("Stopped, nothing changed", &[])));
                return Err(self::stopped());
            }
            if started.elapsed() >= WAITING {
                each(Event::new(
                    Kind::Fail,
                    &t(
                        "%s went on for 10 minutes, so nothing changed: try again once it ends",
                        &[&holder],
                    ),
                ));
                return Err(ending(FAILED));
            }
            thread::sleep(PAUSE);
        }
        if said {
            each(Event::new(Kind::Done, ""));
        }
        Ok(())
    }

    fn finish(&self, each: &mut dyn FnMut(Event)) {
        let _held = events::hold();
        each(Event::new(
            Kind::Busy,
            &t("Finishing what dpkg left undone", &[]),
        ));
        let args: Vec<String> = ["--force-confdef", "--force-confold", "--configure", "-a"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        let (ending, _) = self.follow("dpkg", &args, FINISHING, None, each, &|| false);
        if ending.ok() && !self.interrupted() {
            each(Event::new(
                Kind::Ok,
                &t("Finished what dpkg left undone", &[]),
            ));
        } else {
            each(Event::new(
                Kind::Warn,
                &t(
                    "Finishing what dpkg left undone failed, so apt-get tries anyway",
                    &[],
                ),
            ));
        }
    }

    fn apt(&self, each: &mut dyn FnMut(Event), stopped: &dyn Fn() -> bool) -> Ending {
        let mut ends = [0 as libc::c_int; 2];
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            let error = io::Error::last_os_error().to_string();
            each(Event::new(
                Kind::Fail,
                &t("%s can't start: %s", &[&"apt-get", &error]),
            ));
            return ending(FAILED);
        }
        let status = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let mut args = vec!["-o".to_string(), format!("APT::Status-Fd={}", ends[1])];
        args.extend(OPTIONS.iter().map(|option| option.to_string()));
        args.extend(self.args());
        let (ending, changed) =
            self.follow("apt-get", &args, self.limit, Some(status), each, stopped);
        if ending.ok() {
            return ending;
        }
        if ending.stopped && !changed {
            each(Event::new(Kind::Skip, &t("Stopped, nothing changed", &[])));
            return ending;
        }
        let missing = ending.errors.lines().find_map(unfetched);
        if let Some(why) = missing.filter(|_| self.changes()) {
            each(Event::new(Kind::Fail, &why));
            return ending;
        }
        let why = ending
            .errors
            .lines()
            .rev()
            .find(|line| line.starts_with("E:"))
            .map_or_else(
                || ending.to_string(),
                |line| line.trim_start_matches("E:").trim().to_string(),
            );
        let half = self.half();
        let text = if half.is_empty() {
            t("apt-get failed: %s", &[&why])
        } else {
            t(
                "apt-get failed: %s, and dpkg left %s half set up",
                &[&why, &listed(&half)],
            )
        };
        each(Event::new(Kind::Fail, &text));
        ending
    }

    fn follow(
        &self,
        program: &str,
        args: &[String],
        limit: Duration,
        status: Option<(OwnedFd, OwnedFd)>,
        each: &mut dyn FnMut(Event),
        stopped: &dyn Fn() -> bool,
    ) -> (Ending, bool) {
        let mut runner = Limit::of(limit).english();
        for (key, value) in QUIET {
            runner = runner.env(key, value);
        }
        let (reading, writing) = status.unzip();
        let (name, args) = self.program(program, args);
        let mut command = runner.command(&name, &args);
        if let Some(fd) = writing.as_ref().map(AsRawFd::as_raw_fd) {
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let spawned = command.spawn();
        drop(writing);
        let child = match spawned {
            Ok(child) => child,
            Err(error) => {
                each(Event::new(
                    Kind::Fail,
                    &t("%s can't start: %s", &[&program, &error.to_string()]),
                ));
                return (ending(FAILED), false);
            }
        };
        let mut heard = Heard {
            lines: Default::default(),
            progress: Progress::default(),
            errors: Vec::new(),
            each,
            stopped,
            hold: None,
            told: false,
        };
        let ended = runner
            .follow(child, reading, &mut heard)
            .unwrap_or_default();
        for pipe in 0..3 {
            let mut found = Vec::new();
            heard.lines[pipe]
                .end(&mut |line| found.push(String::from_utf8_lossy(line).into_owned()));
            for line in found {
                heard.line(pipe, &line);
            }
        }
        let ending = Ending {
            code: ended.code,
            signal: ended.signal,
            timed_out: ended.timed_out,
            stopped: ended.stopped,
            left: ended.left,
            errors: heard.errors.join("\n"),
        };
        (ending, heard.hold.is_some())
    }
}

impl Watcher for Heard<'_> {
    fn heard(&mut self, pipe: usize, data: &[u8]) -> bool {
        let mut found = Vec::new();
        self.lines[pipe.min(2)].feed(data, &mut |line| {
            found.push(String::from_utf8_lossy(line).into_owned())
        });
        for line in found {
            self.line(pipe, &line);
        }
        false
    }

    fn stopped(&mut self) -> bool {
        let stop = (self.stopped)();
        if stop && self.hold.is_some() && !self.told {
            self.told = true;
            (self.each)(Event::new(
                Kind::Note,
                &t(
                    "Packages are being changed now, so this finishes first",
                    &[],
                ),
            ));
        }
        stop
    }

    fn held(&self) -> bool {
        self.hold.is_some()
    }
}

impl Heard<'_> {
    fn line(&mut self, pipe: usize, line: &str) {
        let line = line.trim_end();
        if line.is_empty() || line.ends_with(LEFT_OUT) {
            return;
        }
        if pipe < 2 {
            if line.starts_with("E:") || line.starts_with("W:") {
                self.errors.push(line.to_string());
            }
            if IMAGES.iter().any(|start| line.starts_with(start)) {
                self.progress.image(self.each);
            }
            (self.each)(Event::new(Kind::Log, line));
            return;
        }
        if line.starts_with("pmstatus:") && self.hold.is_none() {
            self.hold = Some(events::hold());
        }
        self.progress.heard(line, self.each);
    }
}

fn step(message: &str) -> Option<Step> {
    const STEPS: [(&str, Step); 12] = [
        ("Preparing to configure", Step::SettingUp),
        ("Preparing for removal", Step::Removing),
        ("Preparing to completely remove", Step::Removing),
        ("Completely remov", Step::Removing),
        ("Remov", Step::Removing),
        ("Configuring", Step::SettingUp),
        ("Installed", Step::SettingUp),
        ("Running post-installation trigger", Step::SettingUp),
        ("Preparing", Step::Unpacking),
        ("Unpacking", Step::Unpacking),
        ("Installing", Step::Unpacking),
        ("Retrieving", Step::Downloading),
    ];
    STEPS
        .iter()
        .find(|(start, _)| message.starts_with(start))
        .map(|(_, step)| *step)
}

fn said(step: Step, package: &str) -> String {
    match (step, package) {
        (Step::Downloading, _) => t("Downloading", &[]),
        (Step::Unpacking, "") => t("Unpacking", &[]),
        (Step::SettingUp, "") => t("Setting up", &[]),
        (Step::Removing, "") => t("Removing", &[]),
        (Step::Unpacking, package) => t("Unpacking %s", &[&package]),
        (Step::SettingUp, package) => t("Setting up %s", &[&package]),
        (Step::Removing, package) => t("Removing %s", &[&package]),
    }
}

fn heading(step: Step) -> String {
    match step {
        Step::Downloading => t("Downloading packages", &[]),
        Step::Unpacking => t("Unpacking packages", &[]),
        Step::SettingUp => t("Setting packages up", &[]),
        Step::Removing => t("Removing packages", &[]),
    }
}

impl Progress {
    fn heard(&mut self, line: &str, each: &mut dyn FnMut(Event)) {
        let mut fields = line.splitn(4, ':');
        let (Some(kind), Some(what), Some(percent), Some(message)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return;
        };
        let percent = percent
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|percent| percent.is_finite())
            .map_or(0, |percent| percent.clamp(0.0, 100.0).round() as u64);
        match kind {
            "pmstatus" => {
                let Some(next) = step(message) else {
                    return;
                };
                let package = if what == "dpkg-exec" { "" } else { what };
                self.moved(next, percent, &said(next, package), each);
            }
            "dlstatus" => self.moved(
                Step::Downloading,
                percent,
                &said(Step::Downloading, ""),
                each,
            ),
            "pmerror" => each(Event::new(
                Kind::Warn,
                &format!("{what}: {}", message.trim()),
            )),
            _ => {}
        }
    }

    fn image(&mut self, each: &mut dyn FnMut(Event)) {
        let step = self.step.unwrap_or(Step::SettingUp);
        self.moved(step, self.done, &t("Building the boot image", &[]), each);
    }

    fn moved(&mut self, next: Step, percent: u64, text: &str, each: &mut dyn FnMut(Event)) {
        let fresh_phase = match self.step {
            None => true,
            Some(Step::Downloading) => next != Step::Downloading,
            Some(_) => false,
        };
        if self.step != Some(next) {
            self.step = Some(next);
            each(Event::new(Kind::Busy, &heading(next)));
        }
        if fresh_phase {
            self.done = 0;
        }
        let done = percent.max(self.done);
        if done != self.done || text != self.last {
            self.done = done;
            self.last = text.to_string();
            each(Event::progress(text, done, 100));
        }
    }
}
