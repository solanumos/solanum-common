use gtk::prelude::*;
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, caption, said};
use crate::words::t;

struct Toggle(gtk::Switch);

fn word(on: bool) -> String {
    t(if on { "On" } else { "Off" }, &[])
}

fn yes(on: bool) -> String {
    String::from(if on { "yes" } else { "no" })
}

impl Control for Toggle {
    fn set(&self, value: &str) -> Option<String> {
        let on = match value {
            "yes" => true,
            "no" => false,
            _ => return None,
        };
        self.0.set_active(on);
        Some(yes(on))
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        said(&[("Space", "on or off")])
    }

    fn activate(&self, _: &Row) {
        self.0.set_active(!self.0.is_active());
    }

    fn spoken(&self, value: &str) -> String {
        word(value == "yes")
    }
}

impl Row {
    pub fn toggle(label: &str, on: bool) -> Row {
        let switch = gtk::Switch::builder().active(on).focusable(false).build();
        let shown = caption(&word(on), "word");
        shown.set_wrap(false);
        let widgets = [shown.upcast_ref(), switch.upcast_ref()];
        let row = Row::build(label, "toggle", yes(on), Toggle(switch.clone()), &widgets);
        row.labels(&switch);
        let weak = row.downgrade();
        switch.connect_active_notify(move |switch| {
            shown.set_text(&word(switch.is_active()));
            weak.with(|row| row.report(yes(switch.is_active())));
        });
        row
    }
}
