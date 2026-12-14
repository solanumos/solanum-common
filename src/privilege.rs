use std::env;
use std::error::Error;
use std::ffi::{CStr, OsStr, OsString};
use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::{self, Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::events::{self, Ending, Event, Events, Kind};
use crate::lock::named;
use crate::log;
use crate::paths;
use crate::words::t;

pub const PKEXEC: &str = "/usr/bin/pkexec";
pub const LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
pub const FAILED: i32 = 1;
pub const REFUSED: i32 = 2;
pub const TOO_LONG: i32 = 124;
pub const DISMISSED: i32 = 126;
pub const NOT_ALLOWED: i32 = 127;
const WAITING: Duration = Duration::from_secs(60 * 60);
const GRACE: Duration = Duration::from_secs(30);
const ENDING: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_millis(100);
const MOST: usize = 100;
const LONGEST: usize = 4096;
const SAFE_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";
const KEPT: [&str; 6] = [
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "SOLANUM_LANGUAGE",
    "TERM",
    "DBUS_SYSTEM_BUS_ADDRESS",
];
const RAISED: [libc::__rlimit_resource_t; 4] = [
    libc::RLIMIT_FSIZE,
    libc::RLIMIT_CPU,
    libc::RLIMIT_DATA,
    libc::RLIMIT_NOFILE,
];
const VENDOR: &str = "SolanumOS";
const VENDOR_URL: &str = "https://github.com/solanumos";

static LATE: AtomicBool = AtomicBool::new(false);
static WAITED: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicBool = AtomicBool::new(false);

type Handler = Box<dyn Fn(&Call) -> Result<(), Box<dyn Error>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    helper: String,
    action: String,
    verb: String,
    args: Vec<String>,
    limit: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub uid: u32,
    pub name: String,
    pub home: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub verb: String,
    pub args: Vec<String>,
    pub caller: Caller,
}

struct Verb {
    name: String,
    group: String,
    action: String,
    patterns: Vec<String>,
    takes: Option<RangeInclusive<usize>>,
    dashes: bool,
    kept: bool,
    described: Option<(String, String)>,
    limit: Duration,
    handler: Handler,
}

pub struct Helper {
    name: String,
    group: String,
    verbs: Vec<Verb>,
    problems: Vec<String>,
}

fn verb_name(text: &str) -> bool {
    text.len() <= 64 && text.split('.').all(named)
}

fn anchored(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{pattern})$")).map_err(|error| format!("{pattern}: {error}"))
}

pub(crate) fn pkexec() -> bool {
    unsafe { libc::geteuid() != 0 }
}

pub fn root(helper: &str) -> Root {
    Root {
        helper: helper.to_string(),
        action: String::new(),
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

    pub fn action(mut self, action: &str) -> Root {
        self.action = action.to_string();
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
        let action = self.action.is_empty() || verb_name(&self.action);
        if !named(&self.helper) || !verb_name(&self.verb) || !action {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}-helper {} isn't a helper's verb", self.helper, self.verb),
            ));
        }
        let pkexec = pkexec();
        let mut command = if pkexec {
            let mut command = Command::new(PKEXEC);
            command.arg(self.path());
            command
        } else {
            Command::new(self.path())
        };
        if !self.action.is_empty() && self.action != self.verb {
            command.arg(&self.action);
        }
        command.arg(&self.verb).args(&self.args);
        let mut events = Events::start(command, self.limit)?;
        events.pkexec = pkexec;
        Ok(events)
    }
}

fn plain(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains(['&', '<'])
}

impl Verb {
    fn count(&self) -> RangeInclusive<usize> {
        self.takes
            .clone()
            .unwrap_or(self.patterns.len()..=self.patterns.len())
    }

    fn check(&self) -> Result<Vec<Regex>, String> {
        if !verb_name(&self.name) || !verb_name(&self.action) {
            return Err(format!("{:?} isn't a verb's name", self.name));
        }
        let count = self.count();
        if count.start() > count.end() || *count.end() > MOST {
            return Err(format!("{} takes {count:?} arguments", self.name));
        }
        if self.patterns.is_empty() && *count.end() > 0 {
            return Err(format!("{} takes arguments but has no pattern", self.name));
        }
        self.patterns
            .iter()
            .map(|pattern| anchored(pattern))
            .collect()
    }

    fn accepts(&self, args: &[String]) -> Result<(), String> {
        let count = self.count();
        if !count.contains(&args.len()) {
            let (least, most) = (*count.start(), *count.end());
            return Err(if least == most {
                t(
                    "%s takes %d arguments, not %d",
                    &[&self.name, &least, &args.len()],
                )
            } else {
                t(
                    "%s takes %d to %d arguments, not %d",
                    &[&self.name, &least, &most, &args.len()],
                )
            });
        }
        let patterns = self.check()?;
        for (at, arg) in args.iter().enumerate() {
            let pattern = &patterns[at.min(patterns.len().saturating_sub(1))];
            let dashed = !self.dashes && arg.starts_with('-');
            if dashed || arg.len() > LONGEST || !pattern.is_match(arg) {
                return Err(t(
                    "Argument %d of %s isn't one it takes",
                    &[&(at + 1), &self.name],
                ));
            }
        }
        Ok(())
    }
}

fn account(uid: u32) -> Option<(String, PathBuf)> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let code = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if code != 0 || found.is_null() || entry.pw_name.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(entry.pw_name) }
        .to_string_lossy()
        .into_owned();
    let home = PathBuf::from(OsStr::from_bytes(
        unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes(),
    ));
    Some((name, home))
}

fn caller() -> Caller {
    let uid = ["PKEXEC_UID", "SUDO_UID"]
        .iter()
        .find_map(|key| env::var(key).ok()?.trim().parse::<u32>().ok())
        .unwrap_or_else(|| unsafe { libc::getuid() });
    let (name, home) = account(uid).unwrap_or_default();
    Caller { uid, name, home }
}

fn settle() {
    unsafe {
        libc::setsid();
        libc::umask(0o022);
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM] {
            libc::signal(signal, libc::SIG_DFL);
        }
        for resource in RAISED {
            let mut limit: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(resource, &mut limit) == 0 {
                limit.rlim_cur = limit.rlim_max;
                libc::setrlimit(resource, &limit);
            }
        }
    }
    let _ = env::set_current_dir("/");
    let gone: Vec<OsString> = env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| {
            let key = key.to_string_lossy();
            !KEPT.contains(&key.as_ref()) && !key.starts_with("LC_")
        })
        .collect();
    for key in gone {
        unsafe { env::remove_var(key) };
    }
    unsafe { env::set_var("PATH", SAFE_PATH) };
}

fn refused(program: &str, why: &str) -> ExitCode {
    events::send(&Event::new(Kind::Fail, why));
    log::warn(format_args!("{program} refused: {why}"));
    ExitCode::from(REFUSED as u8)
}

fn late(verb: &str, why: &str) -> ExitCode {
    if !TOLD.swap(true, Ordering::SeqCst) {
        events::send(&Event::new(Kind::Fail, &t(why, &[&verb])));
    }
    ExitCode::from(TOO_LONG as u8)
}

fn others() -> Vec<libc::pid_t> {
    let me = process::id() as libc::pid_t;
    let leader = unsafe { libc::getsid(0) } == me;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let all: Vec<[libc::pid_t; 3]> = entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let fields: Vec<&str> = stat.rsplit_once(") ")?.1.split_whitespace().collect();
            let parent = fields.get(1)?.parse().ok()?;
            let session = fields.get(3)?.parse().ok()?;
            (fields[0] != "Z").then_some([pid, parent, session])
        })
        .collect();
    let mut found = vec![me];
    let mut before = 0;
    while before < found.len() {
        before = found.len();
        for [pid, parent, session] in &all {
            let ours = (leader && *session == me) || found.contains(parent);
            if ours && !found.contains(pid) {
                found.push(*pid);
            }
        }
    }
    found.retain(|pid| *pid != me);
    found
}

fn end_others() -> bool {
    for (signal, pause) in [(libc::SIGTERM, ENDING), (libc::SIGKILL, TICK * 10)] {
        let found = others();
        if found.is_empty() {
            return true;
        }
        for pid in found {
            unsafe { libc::kill(pid, signal) };
        }
        thread::sleep(pause);
    }
    others().is_empty()
}

fn watch(program: String, verb: String, limit: Duration) {
    let _ = thread::Builder::new()
        .name("deadline".to_string())
        .spawn(move || {
            thread::sleep(limit);
            WAITED.store(events::held(), Ordering::SeqCst);
            LATE.store(true, Ordering::SeqCst);
            events::stop_here();
            log::warn(format_args!("{program} {verb} reached its time limit"));
            let mut end = Instant::now() + GRACE;
            while Instant::now() < end {
                if events::held() {
                    WAITED.store(true, Ordering::SeqCst);
                    end = Instant::now() + GRACE;
                }
                thread::sleep(TICK);
            }
            let why = if end_others() {
                "%s reached its time limit, so it was stopped"
            } else {
                "%s reached its time limit, and what it started is still running"
            };
            log::error(format_args!("{program} {verb} didn't stop in time"));
            let _ = late(&verb, why);
            process::exit(TOO_LONG);
        });
}

impl Helper {
    pub fn new(name: &str) -> Helper {
        Helper {
            name: name.to_string(),
            group: name.to_string(),
            verbs: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn group(mut self, group: &str) -> Helper {
        self.group = group.to_string();
        self
    }

    pub fn verb(
        mut self,
        name: &str,
        pattern: &str,
        handler: impl Fn(&Call) -> Result<(), Box<dyn Error>> + 'static,
    ) -> Helper {
        let patterns = if pattern.is_empty() {
            Vec::new()
        } else {
            vec![pattern.to_string()]
        };
        self.verbs.push(Verb {
            name: name.to_string(),
            group: self.group.clone(),
            action: name.to_string(),
            patterns,
            takes: None,
            dashes: false,
            kept: false,
            described: None,
            limit: LIMIT,
            handler: Box::new(handler),
        });
        self
    }

    fn last(&mut self, what: &str) -> Option<&mut Verb> {
        if self.verbs.is_empty() {
            self.problems.push(format!("{what} comes before any verb"));
        }
        self.verbs.last_mut()
    }

    pub fn then(mut self, pattern: &str) -> Helper {
        if let Some(verb) = self.last("then") {
            verb.patterns.push(pattern.to_string());
        }
        self
    }

    pub fn takes(mut self, count: RangeInclusive<usize>) -> Helper {
        if let Some(verb) = self.last("takes") {
            verb.takes = Some(count);
        }
        self
    }

    pub fn dashes(mut self) -> Helper {
        if let Some(verb) = self.last("dashes") {
            verb.dashes = true;
        }
        self
    }

    pub fn action(mut self, action: &str) -> Helper {
        if let Some(verb) = self.last("action") {
            verb.action = action.to_string();
        }
        self
    }

    pub fn kept(mut self) -> Helper {
        if let Some(verb) = self.last("kept") {
            verb.kept = true;
        }
        self
    }

    pub fn describe(mut self, description: &str, message: &str) -> Helper {
        if let Some(verb) = self.last("describe") {
            verb.described = Some((description.to_string(), message.to_string()));
        }
        self
    }

    pub fn within(mut self, limit: Duration) -> Helper {
        if let Some(verb) = self.last("within") {
            verb.limit = limit;
        }
        self
    }

    fn told(&self, action: &str) -> (String, String) {
        let described = self
            .verbs
            .iter()
            .filter(|verb| verb.action == action)
            .find_map(|verb| verb.described.clone());
        described.unwrap_or_else(|| {
            (
                t("Run %s as an administrator", &[&action]),
                t(
                    "An administrator's password is needed to run %s",
                    &[&action],
                ),
            )
        })
    }

    fn keeps(&self, action: &str) -> bool {
        self.verbs
            .iter()
            .any(|verb| verb.action == action && verb.kept)
    }

    pub fn program(&self) -> String {
        format!("{}-helper", self.name)
    }

    fn check(&self) -> Result<(), String> {
        if let Some(problem) = self.problems.first() {
            return Err(problem.clone());
        }
        if !named(&self.name) {
            return Err(format!("{:?} isn't a helper's name", self.name));
        }
        if self.verbs.is_empty() {
            return Err("there are no verbs".to_string());
        }
        for (at, verb) in self.verbs.iter().enumerate() {
            verb.check()?;
            if !named(&verb.group) {
                return Err(format!("{:?} isn't a group's name", verb.group));
            }
            if self
                .verbs
                .iter()
                .any(|other| other.action == verb.action && other.group != verb.group)
            {
                return Err(format!("{} is in two groups", verb.action));
            }
            if self.verbs[..at].iter().any(|other| other.name == verb.name) {
                return Err(format!("{} is there twice", verb.name));
            }
            if verb.action != verb.name && self.verbs.iter().any(|other| other.name == verb.action)
            {
                return Err(format!("{} is both a verb and an action", verb.action));
            }
            let told = self.told(&verb.action);
            if verb
                .described
                .as_ref()
                .is_some_and(|described| *described != told)
            {
                return Err(format!("the verbs of {} are described apart", verb.action));
            }
            if !plain(&told.0) || !plain(&told.1) {
                return Err(format!(
                    "{} needs a description and a message without & or <",
                    verb.action
                ));
            }
        }
        Ok(())
    }

    pub fn policy(&self) -> Result<String, String> {
        self.check()?;
        let path = paths::helper(&self.program());
        let path = path.to_string_lossy();
        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str("<!DOCTYPE policyconfig PUBLIC \"-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN\" \"http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd\">\n");
        xml.push_str("<policyconfig>\n");
        xml.push_str(&format!("  <vendor>{VENDOR}</vendor>\n"));
        xml.push_str(&format!("  <vendor_url>{VENDOR_URL}</vendor_url>\n"));
        for (at, verb) in self.verbs.iter().enumerate() {
            if self.verbs[..at]
                .iter()
                .any(|other| other.action == verb.action)
            {
                continue;
            }
            let active = if self.keeps(&verb.action) {
                "auth_admin_keep"
            } else {
                "auth_admin"
            };
            let (description, message) = self.told(&verb.action);
            xml.push_str(&format!(
                "  <action id=\"org.solanumos.{}.{}\">\n",
                verb.group, verb.action
            ));
            xml.push_str(&format!("    <description>{description}</description>\n"));
            xml.push_str(&format!("    <message>{message}</message>\n"));
            xml.push_str("    <defaults>\n");
            xml.push_str("      <allow_any>auth_admin</allow_any>\n");
            xml.push_str("      <allow_inactive>auth_admin</allow_inactive>\n");
            xml.push_str(&format!("      <allow_active>{active}</allow_active>\n"));
            xml.push_str("    </defaults>\n");
            xml.push_str(&format!(
                "    <annotate key=\"org.freedesktop.policykit.exec.path\">{path}</annotate>\n"
            ));
            xml.push_str(&format!(
                "    <annotate key=\"org.freedesktop.policykit.exec.argv1\">{}</annotate>\n",
                verb.action
            ));
            xml.push_str("  </action>\n");
        }
        xml.push_str("</policyconfig>\n");
        Ok(xml)
    }

    fn find(&self, args: &[String]) -> Option<(&Verb, usize)> {
        let first = args.first()?;
        if let Some(verb) = self
            .verbs
            .iter()
            .find(|verb| verb.name == *first && verb.action == verb.name)
        {
            return Some((verb, 1));
        }
        let second = args.get(1)?;
        self.verbs
            .iter()
            .find(|verb| verb.action == *first && verb.name == *second)
            .map(|verb| (verb, 2))
    }

    pub fn serve(self) -> ExitCode {
        let program = self.program();
        let args: Vec<OsString> = env::args_os().skip(1).collect();
        if args.first().is_some_and(|first| first == "--policy") {
            return match self.policy() {
                Ok(xml) => {
                    let mut out = io::stdout().lock();
                    match out.write_all(xml.as_bytes()).and_then(|()| out.flush()) {
                        Ok(()) => ExitCode::SUCCESS,
                        Err(_) => ExitCode::from(FAILED as u8),
                    }
                }
                Err(problem) => {
                    eprintln!("{program}: {problem}");
                    ExitCode::from(FAILED as u8)
                }
            };
        }
        if let Err(problem) = self.check() {
            eprintln!("{program}: {problem}");
            return ExitCode::from(FAILED as u8);
        }
        let caller = caller();
        settle();
        if let Err(error) = events::private() {
            eprintln!("{program}: {error}");
            return ExitCode::from(FAILED as u8);
        }
        log::start(&program);
        if unsafe { libc::geteuid() } != 0 {
            return refused(&program, &t("%s works only as root", &[&program]));
        }
        let Some(args) = args
            .iter()
            .map(|arg| arg.to_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
        else {
            return refused(&program, &t("An argument of %s isn't text", &[&program]));
        };
        if args.is_empty() {
            return refused(&program, &t("%s needs a verb", &[&program]));
        }
        let Some((verb, skip)) = self.find(&args) else {
            let asked = args.join(" ");
            return refused(&program, &t("%s has no verb %s", &[&program, &asked]));
        };
        let args = args[skip..].to_vec();
        if let Err(why) = verb.accepts(&args) {
            return refused(&program, &why);
        }
        log::info(format_args!(
            "{} (uid {}) runs {} {}",
            if caller.name.is_empty() {
                "?"
            } else {
                &caller.name
            },
            caller.uid,
            verb.name,
            args.join(" ")
        ));
        watch(program.clone(), verb.name.clone(), verb.limit);
        events::send(&Event::new(Kind::Busy, &self.told(&verb.action).0));
        let call = Call {
            verb: verb.name.clone(),
            args,
            caller,
        };
        let done = (verb.handler)(&call);
        if LATE.load(Ordering::SeqCst) && !(done.is_ok() && WAITED.load(Ordering::SeqCst)) {
            log::warn(format_args!(
                "{program} {} was stopped at its time limit",
                call.verb
            ));
            return late(&call.verb, "%s reached its time limit, so it was stopped");
        }
        match done {
            Ok(()) => {
                log::info(format_args!("{program} {} is done", call.verb));
                ExitCode::SUCCESS
            }
            Err(error) => {
                let why = error.to_string();
                log::warn(format_args!("{program} {} failed: {why}", call.verb));
                if let Some(ending) = error.downcast_ref::<Ending>() {
                    let code = match ending.code {
                        _ if ending.timed_out => TOO_LONG,
                        Some(code @ 1..=255) => code,
                        _ => FAILED,
                    };
                    return ExitCode::from(code as u8);
                }
                events::send(&Event::new(Kind::Fail, &why));
                ExitCode::from(FAILED as u8)
            }
        }
    }
}
