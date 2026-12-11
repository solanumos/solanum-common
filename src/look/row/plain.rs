use gtk::prelude::*;
use gtk4 as gtk;

use super::Row;
use crate::look::caption;

impl Row {
    pub fn note(label: &str, detail: &str) -> Row {
        let shown = caption(detail, "detail");
        shown.set_xalign(1.0);
        let row = Row::build(label, "note", &[shown.upcast_ref()]);
        row.set_activatable(false);
        row
    }
}
