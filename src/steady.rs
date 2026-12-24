use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::log;
use crate::run::Limit;

const SYSTEMD: &str = "/run/systemd/system";
const GROUP: &str = "/proc/self/cgroup";
const SERVICES: &str = "/system.slice/";
const ASKING: u64 = 5;
const MOVING: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_millis(20);
const HELD_OFF: &str = "--what=sleep:shutdown:handle-lid-switch";
const MANAGER: [&str; 5] = [
    "call",
    "org.freedesktop.systemd1",
    "/org/freedesktop/systemd1",
    "org.freedesktop.systemd1.Manager",
    "StartTransientUnit",
];

pub(crate) struct Steady(Option<Child>);

fn group() -> String {
    fs::read_to_string(GROUP).unwrap_or_default()
}

fn leave(why: &str) -> io::Result<()> {
    if group().contains(SERVICES) {
        return Ok(());
    }
    let pid = process::id().to_string();
    let unit = format!("solanum-packages-{pid}.scope");
    let mut args = vec!["--system"];
    args.extend(MANAGER);
    args.extend(["ssa(sv)a(sa(sv))", &unit, "fail", "4"]);
    args.extend(["Description", "s", why]);
    args.extend(["PIDs", "au", "1", &pid]);
    args.extend(["CollectMode", "s", "inactive-or-failed"]);
    args.extend(["OOMPolicy", "s", "continue"]);
    args.push("0");
    let asked = Limit::secs(ASKING).english().capture("busctl", &args)?;
    if !asked.ok() {
        return Err(io::Error::other(asked.errors().trim().to_string()));
    }
    let started = Instant::now();
    while !group().contains(&unit) && started.elapsed() < MOVING {
        thread::sleep(TICK);
    }
    Ok(())
}

fn hold(why: &str) -> io::Result<Child> {
    Command::new("systemd-inhibit")
        .args([HELD_OFF, "--who=SolanumOS", "--mode=block"])
        .arg(format!("--why={why}"))
        .arg("cat")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

impl Steady {
    pub(crate) fn new(why: &str) -> Steady {
        if !Path::new(SYSTEMD).is_dir() || unsafe { libc::geteuid() } != 0 {
            return Steady(None);
        }
        if let Err(error) = leave(why) {
            log::warn(format_args!(
                "packages change inside the session, so logging out can cut it: {error}"
            ));
        }
        Steady(hold(why).inspect_err(|error| not_held(error)).ok())
    }
}

fn not_held(why: &dyn std::fmt::Display) {
    log::warn(format_args!(
        "the computer can sleep or turn off while packages change: {why}"
    ));
}

impl Drop for Steady {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        if let Ok(Some(status)) = child.try_wait() {
            not_held(&status);
            return;
        }
        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
    }
}
