use std::env;
use std::error::Error;
use std::ffi::{CStr, OsStr, OsString};
use std::io;
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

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

type Handler = Box<dyn Fn(&Call) -> Result<(), Box<dyn Error>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    helper: String,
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
    patterns: Vec<String>,
    takes: Option<RangeInclusive<usize>>,
    handler: Handler,
}

pub struct Helper {
    name: String,
    verbs: Vec<Verb>,
    problems: Vec<String>,
}

fn verb_name(text: &str) -> bool {
    text.len() <= 64 && text.split('.').all(named)
}

fn anchored(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{pattern})$")).map_err(|error| format!("{pattern}: {error}"))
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

impl Verb {
    fn count(&self) -> RangeInclusive<usize> {
        self.takes
            .clone()
            .unwrap_or(self.patterns.len()..=self.patterns.len())
    }

    fn check(&self) -> Result<Vec<Regex>, String> {
        if !verb_name(&self.name) {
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
            if arg.len() > LONGEST || !pattern.is_match(arg) {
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

impl Helper {
    pub fn new(name: &str) -> Helper {
        Helper {
            name: name.to_string(),
            verbs: Vec::new(),
            problems: Vec::new(),
        }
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
            patterns,
            takes: None,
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
            if self.verbs[..at].iter().any(|other| other.name == verb.name) {
                return Err(format!("{} is there twice", verb.name));
            }
        }
        Ok(())
    }

    fn find(&self, args: &[String]) -> Option<(&Verb, usize)> {
        let first = args.first()?;
        self.verbs
            .iter()
            .find(|verb| verb.name == *first)
            .map(|verb| (verb, 1))
    }

    pub fn serve(self) -> ExitCode {
        let program = self.program();
        let args: Vec<OsString> = env::args_os().skip(1).collect();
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
        events::send(&Event::new(
            Kind::Busy,
            &t("Run %s as an administrator", &[&verb.name]),
        ));
        let call = Call {
            verb: verb.name.clone(),
            args,
            caller,
        };
        let done = (verb.handler)(&call);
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
