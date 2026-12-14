use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const FOLDER: &str = "/run/solanum";
pub const PATH: &str = "/run/solanum/changing";
pub const NOTE: &str = "/run/solanum/changing.by";
const LONGEST: u64 = 4096;
const TRIES: u32 = 20;
const PAUSE: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub name: String,
    pub pid: u32,
    pub since: SystemTime,
}

#[derive(Debug)]
pub enum Busy {
    Held(Holder),
    Failed(io::Error),
}

#[derive(Debug)]
pub struct Held {
    _file: File,
}

pub(crate) fn named(name: &str) -> bool {
    let mut letters = name.chars();
    name.len() <= 64
        && letters
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
        && letters
            .all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-')
}

pub(crate) fn owner(file: &File) -> io::Result<Option<i32>> {
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_GETLK, &mut lock) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((lock.l_type != libc::F_UNLCK as libc::c_short).then_some(lock.l_pid))
}

fn take(file: &File) -> io::Result<bool> {
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &mut lock) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EAGAIN | libc::EACCES) => Ok(false),
        _ => Err(error),
    }
}

fn alive(pid: u32) -> bool {
    pid > 0 && Path::new(&format!("/proc/{pid}")).exists()
}

fn note() -> Option<Holder> {
    let text = crate::fs::read_text(Path::new(NOTE), LONGEST).ok()?;
    let mut lines = text.lines();
    let name = lines.next()?.trim();
    let pid = lines.next()?.trim().parse::<u32>().ok()?;
    let since = lines.next()?.trim().parse::<u64>().ok()?;
    if !named(name) || lines.next().is_some() || !alive(pid) {
        return None;
    }
    Some(Holder {
        name: name.to_string(),
        pid,
        since: UNIX_EPOCH + Duration::from_secs(since),
    })
}

fn noted() -> Holder {
    for _ in 0..TRIES {
        if let Some(holder) = note() {
            return holder;
        }
        thread::sleep(PAUSE);
    }
    Holder {
        name: String::new(),
        pid: 0,
        since: UNIX_EPOCH,
    }
}

fn folder() -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o755).create(FOLDER) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let kind = fs::symlink_metadata(FOLDER)?.file_type();
    if !kind.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{FOLDER} isn't a folder"),
        ));
    }
    Ok(())
}

fn open(write: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(write)
        .create(write)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(PATH)
}

pub fn changing(name: &str) -> Result<Held, Busy> {
    if !named(name) {
        return Err(Busy::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name:?} isn't a name for the lock"),
        )));
    }
    folder().map_err(Busy::Failed)?;
    let file = open(true).map_err(Busy::Failed)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(Busy::Failed)?;
    if !take(&file).map_err(Busy::Failed)? {
        return Err(Busy::Held(noted()));
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let text = format!("{name}\n{}\n{since}\n", std::process::id());
    crate::fs::install(Path::new(NOTE), text.as_bytes(), 0o644).map_err(Busy::Failed)?;
    Ok(Held { _file: file })
}

pub fn holder() -> Option<Holder> {
    match open(false) {
        Ok(file) => owner(&file).ok()?.map(|_| noted()),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => note(),
        Err(_) => None,
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = fs::remove_file(NOTE);
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let name = if self.name.is_empty() {
            "?"
        } else {
            &self.name
        };
        write!(formatter, "{name} (process {})", self.pid)
    }
}

impl fmt::Display for Busy {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Busy::Held(holder) => write!(formatter, "{holder} is changing the system"),
            Busy::Failed(error) => write!(formatter, "the lock at {PATH}: {error}"),
        }
    }
}

impl Error for Busy {}
