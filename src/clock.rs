use std::path::Path;

use crate::words::t;
use crate::{fs, paths};

const SIDE: &str = "vertical.jsonc";
const TWELVE: &str = "%I";
const MOST: u64 = 64 << 10;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

unsafe extern "C" {
    safe fn tzset();
}

fn local(at: i64) -> libc::tm {
    let time: libc::time_t = at;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    tzset();
    unsafe { libc::localtime_r(&time, &mut parts) };
    parts
}

pub fn twelve() -> bool {
    let bar = paths::yours("bar");
    let config = bar.join("config.jsonc");
    let read = |path: &Path| fs::read_text(path, MOST).unwrap_or_default();
    let target = std::fs::read_link(&config).unwrap_or_default();
    let own = read(&config);
    let file = match target.ends_with(SIDE) || own.contains(SIDE) {
        true => "side/clock.jsonc",
        false => "options/clock.jsonc",
    };
    own.contains(TWELVE) || read(&bar.join(file)).contains(TWELVE)
}

pub fn time(hour: i32, minute: i32) -> String {
    if !twelve() {
        return format!("{hour:02}:{minute:02}");
    }
    let part = t(if hour < 12 { "AM" } else { "PM" }, &[]);
    format!("{}:{minute:02} {part}", (hour + 11) % 12 + 1)
}

pub fn clock(at: i64) -> String {
    let parts = local(at);
    time(parts.tm_hour, parts.tm_min)
}

pub fn when(at: i64) -> String {
    let parts = local(at);
    let named = |names: &[&str], at: libc::c_int| {
        let at = usize::try_from(at).unwrap_or(0).min(names.len() - 1);
        t(names[at], &[])
    };
    format!(
        "{} {} {} {} {}",
        named(&DAYS, parts.tm_wday),
        parts.tm_mday,
        named(&MONTHS, parts.tm_mon),
        parts.tm_year + 1900,
        time(parts.tm_hour, parts.tm_min)
    )
}
