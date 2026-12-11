use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{awk, config, fs, log};

const DEFAULT: &str = include_str!("default-theme.toml");
const MOST: u64 = 1 << 20;
const TOKENS: [&str; 6] = ["bg", "fg", "fg-2", "raise", "line", "dim"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub file: Option<PathBuf>,
    pub line: usize,
    pub text: String,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), 0) => write!(out, "{}: {}", file.display(), self.text),
            (Some(file), line) => write!(out, "{}:{line}: {}", file.display(), self.text),
            (None, 0) => write!(out, "{}", self.text),
            (None, line) => write!(out, "line {line}: {}", self.text),
        }
    }
}

impl std::error::Error for Error {}

fn failed(line: usize, text: String) -> Error {
    Error {
        file: None,
        line,
        text,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl fmt::Display for Colour {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

fn linear(channel: u8) -> f64 {
    let value = f64::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn channel(value: f64) -> u8 {
    (value * 255.0).round_ties_even().clamp(0.0, 255.0) as u8
}

impl Colour {
    pub const BLACK: Colour = Colour { r: 0, g: 0, b: 0 };
    pub const WHITE: Colour = Colour {
        r: 255,
        g: 255,
        b: 255,
    };

    pub fn parse(text: &str) -> Option<Colour> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let pair = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
        Some(Colour {
            r: pair(0)?,
            g: pair(2)?,
            b: pair(4)?,
        })
    }

    fn channels(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    fn from_channels([r, g, b]: [u8; 3]) -> Colour {
        Colour { r, g, b }
    }

    pub fn luminance(self) -> f64 {
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    pub fn contrast(self, other: Colour) -> f64 {
        let (one, two) = (self.luminance(), other.luminance());
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }

    pub fn dark(self) -> bool {
        self.contrast(Colour::WHITE) >= self.contrast(Colour::BLACK)
    }

    pub fn mix(self, other: Colour, percent: u8) -> Colour {
        let percent = u32::from(percent.min(100));
        let one = self.channels();
        let two = other.channels();
        Colour::from_channels(std::array::from_fn(|at| {
            let value =
                (u32::from(one[at]) * (100 - percent) + u32::from(two[at]) * percent + 50) / 100;
            value as u8
        }))
    }

    pub fn blend(self, other: Colour, share: f64) -> Colour {
        let one = self.channels();
        let two = other.channels();
        Colour::from_channels(std::array::from_fn(|at| {
            let from = f64::from(one[at]) / 255.0;
            let to = f64::from(two[at]) / 255.0;
            channel(from + (to - from) * share)
        }))
    }

    pub fn readable(self, background: Colour, ratio: f64) -> Colour {
        if self.contrast(background) >= ratio {
            return self;
        }
        let toward = if background.dark() {
            Colour::WHITE
        } else {
            Colour::BLACK
        };
        let mut moved = self;
        let mut percent = 5;
        while percent <= 100 && moved.contrast(background) < ratio {
            moved = self.mix(toward, percent);
            percent += 5;
        }
        moved
    }
}

fn colour_text(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn size_text(value: &str) -> bool {
    let (whole, part) = value.split_once('.').unwrap_or((value, "1"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits(whole) && digits(part)
}

fn token(key: &str) -> bool {
    if TOKENS.contains(&key) {
        return true;
    }
    let Some(number) = key.strip_prefix("color") else {
        return false;
    };
    match number.as_bytes() {
        [digit] => digit.is_ascii_digit(),
        [b'1', digit] => (b'0'..=b'5').contains(digit),
        _ => false,
    }
}

fn plain(text: &str) -> String {
    if let Some(rest) = text.strip_prefix('\'') {
        return rest
            .find('\'')
            .map(|end| &rest[..end])
            .unwrap_or("")
            .to_string();
    }
    if let Some(rest) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut characters = rest.chars();
        while let Some(character) = characters.next() {
            match character {
                '"' => break,
                '\\' => out.extend(characters.next()),
                other => out.push(other),
            }
        }
        return out;
    }
    match text.find('#') {
        Some(at) => text[..at].trim_end_matches([' ', '\t']).to_string(),
        None => text.to_string(),
    }
}

fn records(text: &str) -> Vec<&str> {
    let mut records: Vec<&str> = text.split('\n').collect();
    if text.is_empty() || text.ends_with('\n') {
        records.pop();
    }
    records
}

fn put(list: &mut Vec<(String, String)>, key: &str, value: String) {
    match list.iter_mut().find(|(each, _)| each == key) {
        Some(pair) => pair.1 = value,
        None => list.push((key.to_string(), value)),
    }
}

fn byte(pair: &str) -> u8 {
    u8::from_str_radix(pair, 16).unwrap_or(0)
}

fn slot_at(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(found) = text[start..].find("{{ ") {
        let at = start + found;
        let name = bytes[at + 3..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            .count();
        let end = at + 3 + name;
        if name > 0 && bytes[end..].starts_with(b" }}") {
            return Some((at, end + 3));
        }
        start = at + 1;
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    source: Option<PathBuf>,
    values: Vec<(String, String)>,
    aliases: Vec<(String, String)>,
    resolved: HashMap<String, String>,
    missing: Option<String>,
}

fn standard() -> &'static Theme {
    static STANDARD: OnceLock<Theme> = OnceLock::new();
    STANDARD.get_or_init(|| Theme::parse(DEFAULT).unwrap_or_else(|_| Theme::empty()))
}

impl Default for Theme {
    fn default() -> Theme {
        standard().clone()
    }
}

impl Theme {
    fn empty() -> Theme {
        Theme {
            source: None,
            values: Vec::new(),
            aliases: Vec::new(),
            resolved: HashMap::new(),
            missing: None,
        }
    }

    pub fn parse(text: &str) -> Result<Theme, Error> {
        let mut theme = Theme::empty();
        let mut table = String::new();
        for (index, record) in records(text).into_iter().enumerate() {
            let line = record.trim_start_matches([' ', '\t']);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                table = line.replace(['[', ']', ' ', '\t'], "");
                continue;
            }
            let key = line
                .split('=')
                .next()
                .unwrap_or("")
                .replace([' ', '\t'], "");
            let value = line.split_once('=').map_or(line, |(_, value)| value);
            let value = plain(value.trim_start_matches([' ', '\t']));
            if table == "aliases" {
                put(&mut theme.aliases, &key, value);
            } else if table.is_empty() {
                if token(&key) && !colour_text(&value) {
                    let text = format!("{key} is {value}, which isn't a colour like #RRGGBB");
                    return Err(failed(index + 1, text));
                }
                put(&mut theme.values, &key, value);
            }
        }
        theme.resolve();
        Ok(theme)
    }

    pub fn load(path: &Path) -> Result<Theme, Error> {
        let named = |mut error: Error| {
            error.file = Some(path.to_path_buf());
            error
        };
        let text =
            fs::read_text(path, MOST).map_err(|error| named(failed(0, error.to_string())))?;
        let mut theme = Theme::parse(&text).map_err(named)?;
        theme.source = Some(path.to_path_buf());
        Ok(theme)
    }

    pub fn current() -> Theme {
        let Some(path) = config::find("common", "theme.toml") else {
            log::warn("there's no theme.toml for common, so the default theme is used");
            return Theme::default();
        };
        Theme::load(&path).unwrap_or_else(|error| {
            log::warn(format_args!("{error}; the default theme is used"));
            Theme::default()
        })
    }

    fn resolve(&mut self) {
        let mut resolved: HashMap<String, String> = self.values.iter().cloned().collect();
        loop {
            let mut moved = false;
            for (key, target) in &self.aliases {
                if !resolved.contains_key(key) {
                    if let Some(value) = resolved.get(target).cloned() {
                        resolved.insert(key.clone(), value);
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        let keys: Vec<&str> = self.aliases.iter().map(|(key, _)| key.as_str()).collect();
        self.missing = awk::order(&keys)
            .into_iter()
            .find(|key| !resolved.contains_key(key));
        self.resolved = resolved;
    }

    fn named(&self) -> String {
        self.source.as_ref().map_or_else(
            || String::from("the theme"),
            |path| path.display().to_string(),
        )
    }

    fn slot(&self, name: &str) -> Result<String, String> {
        if let Some(value) = self.resolved.get(name) {
            if value.starts_with('#') && !colour_text(value) {
                return Err(format!(
                    "{name} is {value}, which isn't a colour like #RRGGBB"
                ));
            }
            return Ok(value.clone());
        }
        let (base, kind) = name.rsplit_once('_').unwrap_or(("", name));
        let value = match self.resolved.get(base) {
            Some(value)
                if name.contains('_') && matches!(kind, "strip" | "rgb" | "ansi" | "pt") =>
            {
                value
            }
            _ => return Err(format!("{} has no {name}", self.named())),
        };
        if kind == "pt" {
            if !size_text(value) {
                return Err(format!("{base} isn't a size, so it has no {name}"));
            }
            return Ok(awk::text(awk::value(value) * 3.0 / 4.0));
        }
        if !colour_text(value) {
            return Err(format!("{base} isn't a colour, so it has no {name}"));
        }
        let digits = value[1..].to_ascii_lowercase();
        let rgb = format!(
            "{},{},{}",
            byte(&digits[0..2]),
            byte(&digits[2..4]),
            byte(&digits[4..6])
        );
        Ok(match kind {
            "strip" => value[1..].to_string(),
            "rgb" => rgb,
            _ => format!("38;2;{}", rgb.replace(',', ";")),
        })
    }

    pub fn fill(&self, template: &str) -> Result<String, Error> {
        let lines = records(template);
        if lines.is_empty() {
            return Ok(String::new());
        }
        if let Some(key) = &self.missing {
            let target = self
                .aliases
                .iter()
                .find(|(each, _)| each == key)
                .map_or("", |(_, target)| target.as_str());
            return Err(Error {
                file: self.source.clone(),
                line: 0,
                text: format!("{key} stands for {target}, which it has no value for"),
            });
        }
        let mut out = String::with_capacity(template.len());
        for (index, line) in lines.into_iter().enumerate() {
            let mut rest = line;
            while let Some((start, end)) = slot_at(rest) {
                out.push_str(&rest[..start]);
                let value = self
                    .slot(&rest[start + 3..end - 3])
                    .map_err(|text| failed(index + 1, text))?;
                out.push_str(&value);
                rest = &rest[end..];
            }
            out.push_str(rest);
            out.push('\n');
        }
        Ok(out)
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.resolved.get(key).map(String::as_str)
    }

    pub fn colour(&self, key: &str) -> Colour {
        self.value(key)
            .and_then(Colour::parse)
            .or_else(|| standard().value(key).and_then(Colour::parse))
            .or_else(|| self.value("fg").and_then(Colour::parse))
            .unwrap_or(Colour::WHITE)
    }

    pub fn size(&self, key: &str) -> Option<f64> {
        self.value(key)
            .filter(|value| size_text(value))
            .map(awk::value)
    }

    pub fn keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.values.iter().map(|(key, _)| key.as_str()).collect();
        for (key, _) in &self.aliases {
            if !keys.contains(&key.as_str()) {
                keys.push(key);
            }
        }
        keys
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), Error> {
        let bad_key = key.is_empty()
            || key.starts_with(['#', '['])
            || key.contains(['=', ' ', '\t', '\n', '\r']);
        if bad_key || value.contains(['\n', '\r']) {
            return Err(failed(
                0,
                format!("{key} = {value} can't be a line of theme.toml"),
            ));
        }
        if token(key) && !colour_text(value) {
            return Err(failed(
                0,
                format!("{key} is {value}, which isn't a colour like #RRGGBB"),
            ));
        }
        put(&mut self.values, key, value.to_string());
        self.resolve();
        Ok(())
    }
}

fn quoted(value: &str) -> String {
    if size_text(value) {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

impl fmt::Display for Theme {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (key, value) in &self.values {
            writeln!(out, "{key} = {}", quoted(value))?;
        }
        if !self.aliases.is_empty() {
            writeln!(out, "\n[aliases]")?;
            for (key, target) in &self.aliases {
                writeln!(out, "{key} = {}", quoted(target))?;
            }
        }
        Ok(())
    }
}

const TEXT: f64 = 4.5;
const HUE_CHROMA: f64 = 0.11;
const BRIGHT_CHROMA: f64 = 0.09;
const ACCENT_CHROMA: f64 = 0.04;
const STEPS: usize = 40;
const SLACK: f64 = 1e-4;
const ANGLES: [(&str, f64); 7] = [
    ("red", 25.0),
    ("orange", 55.0),
    ("yellow", 95.0),
    ("green", 145.0),
    ("cyan", 200.0),
    ("blue", 250.0),
    ("magenta", 330.0),
];
const SLOTS: [(&str, usize); 6] = [
    ("red", 1),
    ("green", 2),
    ("yellow", 3),
    ("blue", 4),
    ("magenta", 5),
    ("cyan", 6),
];

fn cube(value: f64) -> f64 {
    value * (value * value)
}

fn oklab(lightness: f64, chroma: f64, hue: f64) -> [f64; 3] {
    let radians = hue * (std::f64::consts::PI / 180.0);
    let (a, b) = (chroma * radians.cos(), chroma * radians.sin());
    let l = cube(lightness + 0.3963377774 * a + 0.2158037573 * b);
    let m = cube(lightness - 0.1055613458 * a - 0.0638541728 * b);
    let s = cube(lightness - 0.0894841775 * a - 1.2914855480 * b);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
}

fn gamma(value: f64) -> f64 {
    if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn oklch(lightness: f64, chroma: f64, hue: f64) -> Colour {
    let inside = |rgb: [f64; 3]| {
        rgb.iter()
            .all(|value| (-SLACK..=1.0 + SLACK).contains(value))
    };
    let mut chroma = chroma;
    while chroma > 0.0 && !inside(oklab(lightness, chroma, hue)) {
        chroma -= 0.002;
    }
    let rgb = oklab(lightness, chroma.max(0.0), hue);
    Colour::from_channels(rgb.map(|value| channel(gamma(value.clamp(0.0, 1.0)))))
}

fn hue_of(colour: Colour) -> (f64, f64) {
    let [r, g, b] = colour.channels().map(linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let x = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let y = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let angle = (y.atan2(x) / (std::f64::consts::PI / 180.0) + 360.0) % 360.0;
    (angle, x.hypot(y))
}

fn nearest_hue(accent: Colour) -> Option<&'static str> {
    let (at, chroma) = hue_of(accent);
    if chroma < ACCENT_CHROMA {
        return None;
    }
    let mut nearest = None;
    let mut distance = 360.0;
    for (name, angle) in ANGLES {
        let gap = (at - angle).abs().min(360.0 - (at - angle).abs());
        if gap < distance {
            nearest = Some(name);
            distance = gap;
        }
    }
    nearest
}

fn hue_for(background: Colour, angle: f64, chroma: f64, target: f64) -> Colour {
    let (mut low, mut high) = (0.0, 1.0);
    let dark = background.dark();
    for _ in 0..STEPS {
        let middle = (low + high) / 2.0;
        if (oklch(middle, chroma, angle).contrast(background) < target) == dark {
            low = middle;
        } else {
            high = middle;
        }
    }
    oklch(if dark { high } else { low }, chroma, angle)
}

fn paint(theme: &mut Theme, key: &str, colour: Colour) {
    put(&mut theme.values, key, colour.to_string());
}

pub fn palette(background: Colour, foreground: Colour, accent: Colour) -> Theme {
    let dark = background.dark();
    let shares = if dark {
        [0.055, 0.102, 0.18, 0.64]
    } else {
        [0.047, 0.098, 0.169, 0.64]
    };
    let [raise, dim, line, mut muted] = shares.map(|share| background.blend(foreground, share));
    let mut share = shares[3];
    while share < 1.0 && muted.contrast(background) < TEXT {
        share += 0.005;
        muted = background.blend(foreground, share);
    }
    let mut theme = Theme::default();
    let mode = if dark { "dark" } else { "light" };
    put(&mut theme.values, "mode", mode.to_string());
    for (key, colour) in [
        ("bg", background),
        ("fg", foreground),
        ("fg-2", muted),
        ("raise", raise),
        ("line", line),
        ("dim", dim),
        ("accent", accent),
        ("color0", background),
        ("color7", foreground),
        ("color8", muted),
        ("color15", foreground),
    ] {
        paint(&mut theme, key, colour);
    }
    let nearest = nearest_hue(accent);
    for (name, slot) in SLOTS {
        let angle = ANGLES
            .iter()
            .find(|(each, _)| *each == name)
            .map_or(0.0, |(_, angle)| *angle);
        let (low, high) = if name == "yellow" {
            (7.5, 9.5)
        } else {
            (6.0, 8.0)
        };
        let (base, bright) = match nearest {
            None => (muted, foreground),
            Some(hue) if hue == name => (accent, hue_for(background, angle, BRIGHT_CHROMA, high)),
            Some(_) => (
                hue_for(background, angle, HUE_CHROMA, low),
                hue_for(background, angle, BRIGHT_CHROMA, high),
            ),
        };
        paint(&mut theme, &format!("color{slot}"), base);
        paint(&mut theme, &format!("color{}", slot + 8), bright);
    }
    theme.resolve();
    theme
}
