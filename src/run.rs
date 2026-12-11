use std::ffi::{CString, OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GRACE: Duration = Duration::from_secs(3);
const DRAIN: Duration = Duration::from_secs(1);
const LATE: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
const MOST: usize = 1 << 20;
const CHUNK: usize = 1 << 16;

#[derive(Clone, Debug)]
pub struct Limit {
    time: Duration,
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

fn nonblocking(fd: RawFd) -> io::Result<()> {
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

fn group(pid: libc::pid_t, signal: libc::c_int) -> bool {
    let sent = unsafe { libc::kill(-pid, signal) } == 0;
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

fn take<R: Read>(pipe: &mut Option<R>, data: &mut Vec<u8>, most: usize) -> bool {
    let mut buffer = vec![0u8; CHUNK];
    while let Some(reader) = pipe {
        match reader.read(&mut buffer) {
            Ok(0) => *pipe = None,
            Ok(count) => {
                let room = most.saturating_add(1).saturating_sub(data.len());
                data.extend_from_slice(&buffer[..count.min(room)]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => *pipe = None,
        }
    }
    if data.len() > most {
        data.truncate(most);
        return true;
    }
    false
}

fn wait(fds: &[(RawFd, libc::c_short)], timeout: Option<Duration>) {
    let mut polled: Vec<libc::pollfd> = fds
        .iter()
        .map(|&(fd, events)| libc::pollfd {
            fd,
            events,
            revents: 0,
        })
        .collect();
    let millis = timeout.map_or(-1, |timeout| {
        timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int
    });
    unsafe {
        libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, millis);
    }
}

impl Limit {
    pub fn secs(seconds: u64) -> Limit {
        Limit::of(Duration::from_secs(seconds))
    }

    pub fn millis(millis: u64) -> Limit {
        Limit::of(Duration::from_millis(millis))
    }

    fn of(time: Duration) -> Limit {
        Limit {
            time,
            most: MOST,
            input: None,
            env: Vec::new(),
        }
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

    pub fn capture<S: AsRef<OsStr>>(&self, program: &str, args: &[S]) -> io::Result<Output> {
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
        let mut child = command.spawn()?;
        match self.watch(&mut child) {
            Ok((output, false)) => Ok(output),
            Ok((output, true)) => {
                let _ = reap(child);
                Ok(output)
            }
            Err(error) => {
                group(child.id() as libc::pid_t, libc::SIGKILL);
                let _ = reap(child);
                Err(error)
            }
        }
    }

    fn watch(&self, child: &mut Child) -> io::Result<(Output, bool)> {
        let pid = child.id() as libc::pid_t;
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let mut stdin = child.stdin.take();
        let fds = [
            stdout.as_ref().map(AsRawFd::as_raw_fd),
            stderr.as_ref().map(AsRawFd::as_raw_fd),
            stdin.as_ref().map(AsRawFd::as_raw_fd),
        ];
        for fd in fds.into_iter().flatten() {
            nonblocking(fd)?;
        }
        let waiter = pidfd(pid);
        let input = self.input.as_deref().unwrap_or_default();
        let mut fed = 0;
        let mut output = Output::default();
        let deadline = Instant::now().checked_add(self.time);
        let mut ended: Option<Instant> = None;
        let mut killed: Option<Instant> = None;
        let mut gone: Option<Instant> = None;
        let mut stuck = false;
        loop {
            if gone.is_none() && exited(pid) {
                gone = Some(Instant::now());
                stdin = None;
            }
            let now = Instant::now();
            let until = match (gone, ended) {
                (Some(_), _) if stdout.is_none() && stderr.is_none() => break,
                (Some(at), Some(term)) => {
                    let last = (at + DRAIN).max(term + GRACE);
                    if now >= last {
                        break;
                    }
                    Some(last)
                }
                (Some(at), None) if now >= at + DRAIN => {
                    group(pid, libc::SIGTERM);
                    ended = Some(now);
                    Some(now + GRACE)
                }
                (Some(at), None) => Some(at + DRAIN),
                (None, None) if deadline.is_some_and(|deadline| now >= deadline) => {
                    output.timed_out = true;
                    ended = Some(now);
                    if !group(pid, libc::SIGTERM) {
                        stuck = true;
                        break;
                    }
                    Some(now + GRACE)
                }
                (None, None) => deadline,
                (None, Some(at)) => match killed {
                    None if now >= at + GRACE => {
                        if !group(pid, libc::SIGKILL) {
                            stuck = true;
                            break;
                        }
                        killed = Some(now);
                        Some(now + LATE)
                    }
                    None => Some(at + GRACE),
                    Some(kill) if now >= kill + LATE => {
                        stuck = true;
                        break;
                    }
                    Some(kill) => Some(kill + LATE),
                },
            };
            let mut watched: Vec<(RawFd, libc::c_short)> = Vec::new();
            for pipe in [
                stdout.as_ref().map(AsRawFd::as_raw_fd),
                stderr.as_ref().map(AsRawFd::as_raw_fd),
            ]
            .into_iter()
            .flatten()
            {
                watched.push((pipe, libc::POLLIN));
            }
            if let Some(pipe) = &stdin {
                watched.push((pipe.as_raw_fd(), libc::POLLOUT));
            }
            if let (Some(fd), None) = (&waiter, gone) {
                watched.push((fd.as_raw_fd(), libc::POLLIN));
            }
            let mut timeout = until.map(|until| until.saturating_duration_since(now));
            if waiter.is_none() {
                timeout = Some(timeout.map_or(TICK, |timeout| timeout.min(TICK)));
            }
            wait(&watched, timeout);
            let over = take(&mut stdout, &mut output.stdout, self.most);
            let over = take(&mut stderr, &mut output.stderr, self.most) || over;
            if over {
                output.cut_short = true;
                if gone.is_none() && ended.is_none() {
                    group(pid, libc::SIGTERM);
                    ended = Some(Instant::now());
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
        if stuck {
            return Ok((output, true));
        }
        if ended.is_some() {
            group(pid, libc::SIGKILL);
        }
        match child.wait() {
            Ok(status) => {
                output.code = status.code();
                output.signal = status.signal();
            }
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {}
            Err(error) => return Err(error),
        }
        Ok((output, false))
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
    let child = command.spawn()?;
    reap(child)
}
