use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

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
