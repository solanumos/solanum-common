const SIZES: [usize; 6] = [13, 127, 1021, 8191, 16381, 32749];

fn blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

fn decimal_end(bytes: &[u8]) -> usize {
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(at);
    at += whole;
    let mut seen = whole > 0;
    if bytes.get(at) == Some(&b'.') {
        let part = digits(at + 1);
        if part > 0 || seen {
            seen = true;
            at += 1 + part;
        }
    }
    if !seen {
        return 0;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let power = digits(at + 1 + sign);
        if power > 0 {
            at += 1 + sign + power;
        }
    }
    at
}

fn special(text: &[u8]) -> Option<f64> {
    let (sign, word) = text.split_first()?;
    let value = match word.get(..3)?.to_ascii_lowercase().as_slice() {
        b"inf" => f64::INFINITY,
        b"nan" => f64::NAN,
        _ => return None,
    };
    match sign {
        b'+' => Some(value),
        b'-' => Some(-value),
        _ => None,
    }
}

fn hex(text: &[u8]) -> bool {
    let text = text
        .strip_prefix(b"+")
        .or(text.strip_prefix(b"-"))
        .unwrap_or(text);
    text.len() > 1 && text[0] == b'0' && matches!(text[1], b'x' | b'X')
}

fn parse(text: &[u8]) -> f64 {
    std::str::from_utf8(text)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0.0)
}

fn convert(text: &str) -> (f64, bool) {
    let bytes = text.as_bytes();
    let Some(start) = bytes.iter().position(|&byte| !blank(byte)) else {
        return (0.0, false);
    };
    let end = bytes
        .iter()
        .rposition(|&byte| !blank(byte))
        .unwrap_or(start)
        + 1;
    let bytes = &bytes[start..end];
    if bytes[0].is_ascii_alphabetic() {
        return (0.0, false);
    }
    if let Some(value) = special(bytes) {
        return if bytes.len() == 4 {
            (value, true)
        } else {
            (0.0, false)
        };
    }
    if hex(bytes) {
        return (0.0, false);
    }
    let end = decimal_end(bytes);
    (parse(&bytes[..end]), end == bytes.len())
}

pub(crate) fn numeric(text: &str) -> Option<f64> {
    match convert(text) {
        (value, true) => Some(value),
        _ => None,
    }
}

pub(crate) fn value(text: &str) -> f64 {
    convert(text).0
}

fn general(value: f64) -> String {
    let scientific = format!("{value:.5e}");
    let (mantissa, power) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text.to_string()
        }
    };
    if !(-4..6).contains(&power) {
        let sign = if power < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trim(mantissa), power.unsigned_abs());
    }
    let places = usize::try_from(5 - power).unwrap_or(0);
    trim(&format!("{value:.places$}"))
}

pub(crate) fn text(value: f64) -> String {
    if value.is_nan() {
        return String::from(if value.is_sign_negative() {
            "-nan"
        } else {
            "+nan"
        });
    }
    if value.is_infinite() {
        return String::from(if value < 0.0 { "-inf" } else { "+inf" });
    }
    if value.trunc() != value {
        return general(value);
    }
    if value > i64::MIN as f64 && value < i64::MAX as f64 {
        return format!("{}", value as i64);
    }
    format!("{value:.0}")
}

fn integer(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_digit() && first != b'-' {
        return None;
    }
    if bytes.len() > 1 && (first == b'0' || bytes.starts_with(b"-0")) {
        return None;
    }
    if bytes[1..].iter().any(|byte| !byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn hash(text: &str) -> usize {
    let code = text.bytes().fold(0u32, |code, byte| {
        (byte as i8 as i32 as u32).wrapping_add(code.wrapping_mul(65599))
    });
    code as usize
}

fn hashed(keys: &[&str]) -> Vec<String> {
    let mut size = SIZES[0];
    let mut buckets: Vec<Vec<&str>> = vec![Vec::new(); size];
    let mut count = 0;
    for &key in keys {
        if buckets.iter().any(|bucket| bucket.contains(&key)) {
            continue;
        }
        count += 1;
        if count / size > 2 {
            if let Some(&bigger) = SIZES.iter().find(|&&each| each > size) {
                let mut grown: Vec<Vec<&str>> = vec![Vec::new(); bigger];
                for old in &buckets {
                    for &each in old {
                        grown[hash(each) % bigger].insert(0, each);
                    }
                }
                buckets = grown;
                size = bigger;
            }
        }
        buckets[hash(key) % size].insert(0, key);
    }
    buckets.concat().into_iter().map(String::from).collect()
}

pub(crate) fn order(keys: &[&str]) -> Vec<String> {
    if keys.first().and_then(|first| integer(first)).is_none() {
        return hashed(keys);
    }
    let words: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|key| integer(key).is_none())
        .collect();
    let mut numbers: Vec<(i64, &str)> = keys
        .iter()
        .filter_map(|key| integer(key).map(|number| (number, *key)))
        .collect();
    numbers.sort();
    numbers.dedup();
    let mut order = hashed(&words);
    order.extend(numbers.into_iter().map(|(_, key)| key.to_string()));
    order
}
