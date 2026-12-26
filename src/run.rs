use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::log;

const GRACE: Duration = Duration::from_secs(3);
const DRAIN: Duration = Duration::from_secs(1);
const LATE: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
const MOST: usize = 1 << 20;
const STARTING: Duration = Duration::from_secs(5);
const CHUNK: usize = 1 << 16;

#[derive(Clone, Debug)]
pub struct Limit {
    time: Duration,
    grace: Duration,
    most: usize,
    input: Option<Vec<u8>>,
    env: Vec<(OsString, OsString)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub cut_short: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ended {
    pub(crate) code: Option<i32>,
    pub(crate) signal: Option<i32>,
    pub(crate) timed_out: bool,
    pub(crate) stopped: bool,
    pub(crate) cut_short: bool,
    pub(crate) left: bool,
}

pub(crate) trait Watcher {
    fn heard(&mut self, pipe: usize, data: &[u8]) -> bool;

    fn full(&mut self) -> bool {
        false
    }

    fn stopped(&mut self) -> bool {
        false
    }

    fn ask(&mut self) -> Option<Duration> {
        None
    }

    fn held(&self) -> bool {
        false
    }

    fn quiet(&self) -> bool {
        false
    }
}

struct Kept {
    most: usize,
    data: [Vec<u8>; 2],
}

impl Watcher for Kept {
    fn heard(&mut self, pipe: usize, data: &[u8]) -> bool {
        let kept = &mut self.data[pipe.min(1)];
        let room = self.most.saturating_add(1).saturating_sub(kept.len());
        kept.extend_from_slice(&data[..data.len().min(room)]);
        if kept.len() > self.most {
            kept.truncate(self.most);
            return true;
        }
        false
    }

    fn quiet(&self) -> bool {
        true
    }
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out && !self.cut_short
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn errors(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

pub(crate) fn nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn pidfd(pid: libc::pid_t) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    let fd = RawFd::try_from(fd).ok().filter(|fd| *fd >= 0)?;
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn exited(pid: libc::pid_t) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let done = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) };
    if done != 0 {
        return io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD);
    }
    let found = unsafe { info.si_pid() };
    found != 0
}

fn signal(target: libc::pid_t, signal: libc::c_int) -> bool {
    let sent = unsafe { libc::kill(target, signal) } == 0;
    sent || io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
}

fn reap(mut child: Child) -> io::Result<()> {
    thread::Builder::new()
        .name(String::from("reaper"))
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

fn drain(
    pipe: &mut Option<File>,
    which: usize,
    watcher: &mut dyn Watcher,
    chunk: &mut [u8],
) -> bool {
    let mut over = false;
    while let Some(reader) = pipe {
        if watcher.full() {
            break;
        }
        match reader.read(chunk) {
            Ok(0) => *pipe = None,
            Ok(count) => over |= watcher.heard(which, &chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => *pipe = None,
        }
    }
    over
}

fn wait(fds: &[(RawFd, libc::c_short)], timeout: Duration) {
    let mut polled: Vec<libc::pollfd> = fds
        .iter()
        .map(|&(fd, events)| libc::pollfd {
            fd,
            events,
            revents: 0,
        })
        .collect();
    let millis = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int;
    unsafe {
        libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, millis);
    }
}

fn file(fd: impl Into<OwnedFd>) -> File {
    File::from(fd.into())
}

impl Limit {
    pub fn secs(seconds: u64) -> Limit {
        Limit::of(Duration::from_secs(seconds))
    }

    pub fn millis(millis: u64) -> Limit {
        Limit::of(Duration::from_millis(millis))
    }

    pub(crate) fn of(time: Duration) -> Limit {
        Limit {
            time,
            grace: GRACE,
            most: MOST,
            input: None,
            env: Vec::new(),
        }
    }

    pub fn grace(mut self, grace: Duration) -> Limit {
        self.grace = grace;
        self
    }

    pub fn most(mut self, bytes: usize) -> Limit {
        self.most = bytes;
        self
    }

    pub fn feed(mut self, input: impl Into<Vec<u8>>) -> Limit {
        self.input = Some(input.into());
        self
    }

    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Limit {
        self.env
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    pub fn english(self) -> Limit {
        self.env("LC_ALL", "C.UTF-8").env("LANGUAGE", "")
    }

    pub(crate) fn command<S: AsRef<OsStr>>(&self, program: &str, args: &[S]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        for (key, value) in &self.env {
            command.env(key, value);
        }
        command
    }

    pub fn capture<S: AsRef<OsStr>>(&self, program: &str, args: &[S]) -> io::Result<Output> {
        let child = self.command(program, args).spawn()?;
        let mut kept = Kept {
            most: self.most,
            data: [Vec::new(), Vec::new()],
        };
        let ended = self.follow(child, None, &mut kept)?;
        let [stdout, stderr] = kept.data;
        Ok(Output {
            code: ended.code,
            signal: ended.signal,
            timed_out: ended.timed_out,
            cut_short: ended.cut_short,
            stdout,
            stderr,
        })
    }

    pub(crate) fn follow(
        &self,
        mut child: Child,
        extra: Option<OwnedFd>,
        watcher: &mut dyn Watcher,
    ) -> io::Result<Ended> {
        let pid = child.id() as libc::pid_t;
        let target = if unsafe { libc::getpgid(pid) } == pid {
            -pid
        } else {
            pid
        };
        match self.watch(&mut child, target, extra, watcher) {
            Ok((ended, false)) => Ok(ended),
            Ok((ended, true)) => {
                let _ = reap(child);
                Ok(Ended {
                    left: true,
                    ..ended
                })
            }
            Err(error) => {
                signal(target, libc::SIGKILL);
                let _ = reap(child);
                Err(error)
            }
        }
    }

    fn watch(
        &self,
        child: &mut Child,
        target: libc::pid_t,
        extra: Option<OwnedFd>,
        watcher: &mut dyn Watcher,
    ) -> io::Result<(Ended, bool)> {
        let pid = child.id() as libc::pid_t;
        let mut pipes = [
            child.stdout.take().map(file),
            child.stderr.take().map(file),
            extra.map(file),
        ];
        let mut stdin = child.stdin.take().map(file);
        for pipe in pipes.iter().flatten().chain(stdin.iter()) {
            nonblocking(pipe.as_raw_fd())?;
        }
        let waiter = pidfd(pid);
        let input = self.input.as_deref().unwrap_or_default();
        let mut fed = 0;
        let mut chunk = vec![0u8; CHUNK];
        let mut ended = Ended::default();
        let deadline = Instant::now().checked_add(self.time);
        let mut asked: Option<(Instant, Duration)> = None;
        let mut termed: Option<Instant> = None;
        let mut killed: Option<Instant> = None;
        let mut gone: Option<Instant> = None;
        loop {
            if gone.is_none() && exited(pid) {
                gone = Some(Instant::now());
                stdin = None;
            }
            let now = Instant::now();
            let full = watcher.full();
            if gone.is_none() && asked.is_none() && termed.is_none() {
                let late = deadline.is_some_and(|deadline| now >= deadline);
                let stop = watcher.stopped();
                if (late || stop) && !watcher.held() {
                    ended.timed_out = late;
                    ended.stopped = !late;
                    match watcher.ask() {
                        Some(grace) => asked = Some((now, grace)),
                        None if signal(target, libc::SIGTERM) => termed = Some(now),
                        None => return Ok((ended, true)),
                    }
                }
            }
            let until = if let Some(at) = gone {
                if pipes.iter().all(Option::is_none) {
                    break;
                }
                match termed {
                    _ if full => None,
                    None if now >= at + DRAIN => {
                        signal(target, libc::SIGTERM);
                        termed = Some(now);
                        Some(now + self.grace)
                    }
                    None => Some(at + DRAIN),
                    Some(term) => {
                        let last = (at + DRAIN).max(term + self.grace);
                        if now >= last {
                            break;
                        }
                        Some(last)
                    }
                }
            } else if let Some(at) = killed {
                if now >= at + LATE {
                    return Ok((ended, true));
                }
                Some(at + LATE)
            } else if let Some(at) = termed {
                if now < at + self.grace {
                    Some(at + self.grace)
                } else if signal(target, libc::SIGKILL) {
                    killed = Some(now);
                    Some(now + LATE)
                } else {
                    return Ok((ended, true));
                }
            } else if let Some((at, grace)) = asked {
                if now < at + grace {
                    Some(at + grace)
                } else if signal(target, libc::SIGTERM) {
                    termed = Some(now);
                    Some(now + self.grace)
                } else {
                    return Ok((ended, true));
                }
            } else {
                deadline
            };
            let mut watched: Vec<(RawFd, libc::c_short)> = Vec::new();
            if !full {
                for pipe in pipes.iter().flatten() {
                    watched.push((pipe.as_raw_fd(), libc::POLLIN));
                }
            }
            if let Some(pipe) = &stdin {
                watched.push((pipe.as_raw_fd(), libc::POLLOUT));
            }
            if let (Some(fd), None) = (&waiter, gone) {
                watched.push((fd.as_raw_fd(), libc::POLLIN));
            }
            let most = match watcher.quiet() && waiter.is_some() {
                true => Duration::MAX,
                false => TICK,
            };
            let left = until.map(|until| until.saturating_duration_since(now));
            let left = left.map(|left| if left.is_zero() { TICK } else { left });
            wait(&watched, left.unwrap_or(most).min(most));
            let mut over = false;
            for (which, pipe) in pipes.iter_mut().enumerate() {
                over |= drain(pipe, which, watcher, &mut chunk);
            }
            if over {
                ended.cut_short = true;
                if gone.is_none() && termed.is_none() {
                    signal(target, libc::SIGTERM);
                    termed = Some(Instant::now());
                }
            }
            while let Some(pipe) = &mut stdin {
                if fed >= input.len() {
                    stdin = None;
                    break;
                }
                let end = input.len().min(fed + CHUNK);
                match pipe.write(&input[fed..end]) {
                    Ok(count) => fed += count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => stdin = None,
                }
            }
        }
        if termed.is_some() {
            signal(target, libc::SIGKILL);
        }
        match child.wait() {
            Ok(status) => {
                ended.code = status.code();
                ended.signal = status.signal();
            }
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {}
            Err(error) => return Err(error),
        }
        Ok((ended, false))
    }
}
fn runnable(file: &Path) -> bool {
    let Ok(name) = CString::new(file.as_os_str().as_bytes()) else {
        return false;
    };
    file.metadata().is_ok_and(|info| info.is_file())
        && unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0
}

fn installed(program: &str) -> bool {
    if program.contains('/') {
        return runnable(Path::new(program));
    }
    let folders = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/bin:/usr/bin"));
    !program.is_empty()
        && std::env::split_paths(&folders).any(|folder| runnable(&folder.join(program)))
}

pub fn detach<S: AsRef<OsStr>>(program: &str, args: &[S]) -> io::Result<()> {
    if !installed(program) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("there's no program {program}"),
        ));
    }
    let managed = std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|folder| Path::new(&folder).join("systemd/private").exists());
    let mut command = if managed {
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--collect", "--quiet", "--"])
            .arg(program);
        command
    } else {
        Command::new(program)
    };
    command
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let (name, started) = (program.to_string(), Instant::now());
    thread::Builder::new()
        .name(String::from("reaper"))
        .spawn(move || match child.wait() {
            Ok(status) if !status.success() && started.elapsed() < STARTING => {
                log::warn(format_args!("{name} ended as it started: {status}"));
            }
            _ => {}
        })?;
    Ok(())
}
