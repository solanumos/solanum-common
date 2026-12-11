use std::env;
use std::ffi::{CStr, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub const SHARE: &str = "/usr/share/solanum";
pub const LIB: &str = "/usr/lib/solanum";
pub const ETC: &str = "/etc/solanum";

pub fn home() -> PathBuf {
    match env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        _ => account_home().unwrap_or_else(|| PathBuf::from("/")),
    }
}

fn account_home() -> Option<PathBuf> {
    let mut buffer = vec![0u8; 16384];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes();
    (!dir.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(dir)))
}

fn from_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| Path::new(value).is_absolute())
        .map(PathBuf::from)
}

pub fn package(name: &str) -> PathBuf {
    Path::new(SHARE).join(name)
}

pub fn templates(name: &str) -> PathBuf {
    Path::new(SHARE).join("templates").join(name)
}

pub fn default_theme(name: &str) -> PathBuf {
    Path::new(SHARE).join("theme").join(name)
}

pub fn your_theme(name: &str) -> PathBuf {
    state().join("theme").join(name)
}

pub fn yours(name: &str) -> PathBuf {
    home().join(".config/solanum").join(name)
}

pub fn computer(name: &str) -> PathBuf {
    Path::new(ETC).join(name)
}

pub fn state() -> PathBuf {
    home().join(".local/state/solanum")
}

pub fn cache() -> PathBuf {
    from_env("XDG_CACHE_HOME")
        .unwrap_or_else(|| home().join(".cache"))
        .join("solanum")
}

pub fn runtime() -> PathBuf {
    let base = from_env("XDG_RUNTIME_DIR").unwrap_or_else(|| {
        let mut path = OsString::from("/run/user/");
        path.push(unsafe { libc::getuid() }.to_string());
        PathBuf::from(path)
    });
    base.join("solanum")
}

pub fn sway_d() -> PathBuf {
    Path::new(SHARE).join("sway.d")
}

pub fn env_d() -> PathBuf {
    Path::new(SHARE).join("env.d")
}

pub fn reload_d() -> PathBuf {
    Path::new(SHARE).join("reload.d")
}

pub fn menu_d() -> PathBuf {
    Path::new(SHARE).join("menu.d")
}

pub fn helper(name: &str) -> PathBuf {
    Path::new(LIB).join(name)
}
