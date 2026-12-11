use std::path::{Component, Path, PathBuf};

use crate::paths;

pub(crate) fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

pub(crate) fn inside(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('\0')
        && Path::new(file)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

pub fn folders(name: &str) -> [PathBuf; 4] {
    [
        paths::yours(name),
        paths::your_theme(name),
        paths::default_theme(name),
        paths::package(name),
    ]
}

pub fn find(name: &str, file: &str) -> Option<PathBuf> {
    if !plain_name(name) || !inside(file) {
        return None;
    }
    folders(name)
        .into_iter()
        .map(|folder| folder.join(file))
        .find(|path| path.is_file())
}
