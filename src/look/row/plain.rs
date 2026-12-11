use gtk::prelude::*;
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, caption};

struct Note(gtk::Label);

impl Control for Note {
    fn set(&self, value: &str) -> Option<String> {
        self.0.set_text(value);
        Some(value.to_string())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        Vec::new()
    }
}

impl Row {
    pub fn note(label: &str, detail: &str) -> Row {
        let shown = caption(detail, "detail");
        shown.set_xalign(1.0);
        let row = Row::build(
            label,
            "note",
            detail.to_string(),
            Note(shown.clone()),
            &[shown.upcast_ref()],
        );
        row.set_activatable(false);
        row
    }
}
