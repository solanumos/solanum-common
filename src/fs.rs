use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::paths;

const LINKS: usize = 40;
const COPIES: usize = 100;
const STALE: Duration = Duration::from_secs(3600);
const RANDOM: usize = 13;
const MARK: &str = ".solanum-";
const TAIL: &str = ".tmp";
const NAME: usize = 255;
const NOTE: &str = ".trashinfo";

fn failed(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text)
}

pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let info = file.metadata()?;
    if !info.file_type().is_file() {
        return Err(failed(format!("{} isn't a plain file", path.display())));
    }
    let too_big = || failed(format!("{} is bigger than {most} bytes", path.display()));
    if info.len() > most {
        return Err(too_big());
    }
    let mut data = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > most {
        return Err(too_big());
    }
    Ok(data)
}

pub fn read_text(path: &Path, most: u64) -> io::Result<String> {
    let data = read(path, most)?;
    Ok(match String::from_utf8(data) {
        Ok(text) => text,
        Err(bad) => String::from_utf8_lossy(bad.as_bytes()).into_owned(),
    })
}

pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let target = follow(path)?;
    match fs::metadata(&target) {
        Ok(info) if info.file_type().is_file() => {
            let owner = (unsafe { libc::geteuid() } == 0).then(|| (info.uid(), info.gid()));
            replace(&target, data, Some(info.mode() & 0o7777), owner)
        }
        Ok(_) => Err(failed(format!("{} isn't a plain file", target.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => replace(&target, data, None, None),
        Err(error) => Err(error),
    }
}

pub fn install(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    replace(path, data, Some(mode & 0o7777), None)
}

pub fn link(target: &Path, link: &Path) -> io::Result<()> {
    let (folder, name) = split(link)?;
    let temporary = temporary(&folder, name);
    symlink(target, &temporary)?;
    let handle = File::open(&folder).ok();
    if let Err(error) = fs::rename(&temporary, link) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    sweep(&folder, name);
    sync_folder(handle)
}

fn split(path: &Path) -> io::Result<(PathBuf, &OsStr)> {
    let name = path
        .file_name()
        .ok_or_else(|| failed(format!("{} names no file", path.display())))?;
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok((folder, name))
}

fn follow(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..LINKS {
        let Ok(target) = fs::read_link(&path) else {
            return Ok(path);
        };
        path = if target.is_absolute() {
            target
        } else {
            split(&path)?.0.join(target)
        };
    }
    Err(failed(format!(
        "{}: too many levels of symbolic links",
        path.display()
    )))
}

fn replace(
    path: &Path,
    data: &[u8],
    mode: Option<u32>,
    owner: Option<(u32, u32)>,
) -> io::Result<()> {
    let (folder, name) = split(path)?;
    let temporary = temporary(&folder, name);
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode.unwrap_or(0o644))
            .open(&temporary)?;
        file.write_all(data)?;
        if let Some(mode) = mode {
            file.set_permissions(Permissions::from_mode(mode))?;
        }
        if let Some((uid, gid)) = owner {
            std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
        }
        file.sync_all()?;
        drop(file);
        let handle = File::open(&folder).ok();
        fs::rename(&temporary, path)?;
        Ok(handle)
    })();
    let handle = match written {
        Ok(handle) => handle,
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
    };
    sweep(&folder, name);
    sync_folder(handle)
}

fn random() -> u64 {
    let mut bytes = [0u8; 8];
    let got = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if got == bytes.len() as isize {
        return u64::from_ne_bytes(bytes);
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| since.as_nanos() as u64)
        .unwrap_or(0);
    now ^ (u64::from(std::process::id()) << 32)
}

fn base36(mut value: u64) -> String {
    let mut digits = [b'0'; RANDOM];
    for digit in digits.iter_mut().rev() {
        *digit = b"0123456789abcdefghijklmnopqrstuvwxyz"[(value % 36) as usize];
        value /= 36;
    }
    String::from_utf8_lossy(&digits).into_owned()
}

fn cut(name: &OsStr, most: usize) -> &OsStr {
    let bytes = name.as_bytes();
    if bytes.len() <= most {
        return name;
    }
    let mut end = most;
    while end > 0 && bytes[end] & 0xC0 == 0x80 {
        end -= 1;
    }
    OsStr::from_bytes(&bytes[..end])
}

fn stem(name: &OsStr) -> &OsStr {
    cut(name, NAME - 1 - MARK.len() - RANDOM - TAIL.len())
}

fn temporary(folder: &Path, name: &OsStr) -> PathBuf {
    let mut file = OsString::from(".");
    file.push(stem(name));
    file.push(MARK);
    file.push(base36(random()));
    file.push(TAIL);
    folder.join(file)
}

fn sweep(folder: &Path, name: &OsStr) {
    let mut prefix = b".".to_vec();
    prefix.extend_from_slice(stem(name).as_bytes());
    prefix.extend_from_slice(MARK.as_bytes());
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(rest) = file.as_bytes().strip_prefix(prefix.as_slice()) else {
            continue;
        };
        let Some(rest) = rest.strip_suffix(TAIL.as_bytes()) else {
            continue;
        };
        if rest.len() != RANDOM
            || !rest
                .iter()
                .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
        {
            continue;
        }
        let Ok(info) = entry.metadata() else {
            continue;
        };
        let old = info
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > STALE);
        if old && !info.is_dir() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn sync_folder(folder: Option<File>) -> io::Result<()> {
    let Some(folder) = folder else {
        return Ok(());
    };
    match folder.sync_all() {
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        other => other,
    }
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| paths::home().join(".local/share"))
}

fn escaped(path: &Path) -> String {
    let mut text = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

fn local_time() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut at: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut at) }.is_null() {
        return String::from("1970-01-01T00:00:00");
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        at.tm_year + 1900,
        at.tm_mon + 1,
        at.tm_mday,
        at.tm_hour,
        at.tm_min,
        at.tm_sec
    )
}

fn top(folder: &Path, device: u64) -> io::Result<PathBuf> {
    let mut top = folder.to_path_buf();
    while let Some(parent) = top.parent() {
        if fs::metadata(parent)?.dev() != device {
            break;
        }
        top = parent.to_path_buf();
    }
    Ok(top)
}

fn shared(top: &Path) -> Option<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let ours =
        |bin: &Path| fs::symlink_metadata(bin).is_ok_and(|info| info.is_dir() && info.uid() == uid);
    let admin = top.join(".Trash");
    let sticky = fs::symlink_metadata(&admin)
        .is_ok_and(|info| info.is_dir() && info.mode() & libc::S_ISVTX != 0);
    if sticky {
        let bin = admin.join(uid.to_string());
        let _ = DirBuilder::new().mode(0o700).create(&bin);
        if ours(&bin) {
            return Some(bin);
        }
    }
    let bin = top.join(format!(".Trash-{uid}"));
    let _ = DirBuilder::new().mode(0o700).create(&bin);
    ours(&bin).then_some(bin)
}

pub fn trash(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let (folder, name) = split(&absolute)?;
    let device = fs::symlink_metadata(&absolute)?.dev();
    let home = data_home().join("Trash");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home)?;
    if fs::metadata(&home)?.dev() == device {
        return into(&home, &absolute, name, &absolute);
    }
    let folder = fs::canonicalize(&folder)?;
    let top = top(&folder, device)?;
    let Some(bin) = shared(&top) else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "{} is on a disk with no trash we can use",
                absolute.display()
            ),
        ));
    };
    let real = folder.join(name);
    let noted = real.strip_prefix(&top).unwrap_or(&real);
    into(&bin, &absolute, name, noted)
}

fn into(bin: &Path, absolute: &Path, name: &OsStr, noted: &Path) -> io::Result<PathBuf> {
    let (files, info) = (bin.join("files"), bin.join("info"));
    let mut folders = DirBuilder::new();
    folders.recursive(true).mode(0o700);
    folders.create(&files)?;
    folders.create(&info)?;
    for copy in 1..=COPIES {
        let suffix = if copy > 1 {
            format!(" ({copy})")
        } else {
            String::new()
        };
        let mut kept = cut(name, NAME - NOTE.len() - suffix.len()).to_os_string();
        kept.push(&suffix);
        let mut note = kept.clone();
        note.push(NOTE);
        let note = info.join(note);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&note)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let place = files.join(&kept);
        if fs::symlink_metadata(&place).is_ok() {
            drop(file);
            let _ = fs::remove_file(&note);
            continue;
        }
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            escaped(noted),
            local_time()
        );
        let moved = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(absolute, &place));
        if let Err(error) = moved {
            let _ = fs::remove_file(&note);
            return Err(error);
        }
        return Ok(place);
    }
    Err(failed(format!(
        "{}: {COPIES} files with this name are in the trash already",
        absolute.display()
    )))
}
