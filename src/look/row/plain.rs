use gtk::prelude::*;
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, caption};

struct Press(gtk::Button);

struct Note(gtk::Label);

impl Control for Press {
    fn set(&self, value: &str) -> Option<String> {
        self.0.set_label(value);
        Some(value.to_string())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        let word = self.0.label().unwrap_or_default().to_lowercase();
        vec![(String::from("Enter"), word)]
    }

    fn activate(&self, _: &Row) {
        self.0.activate();
    }
}

impl Control for Note {
    fn set(&self, value: &str) -> Option<String> {
        self.0.set_text(value);
        Some(value.to_string())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        Vec::new()
    }

    fn told(&self) -> String {
        self.0.text().to_string()
    }
}

impl Row {
    pub fn button(label: &str, press: &str) -> Row {
        let button = gtk::Button::builder().label(press).focusable(false).build();
        let control = Press(button.clone());
        let row = Row::build(
            label,
            "button",
            press.to_string(),
            control,
            &[button.upcast_ref()],
        );
        let weak = row.downgrade();
        button.connect_clicked(move |button| {
            weak.with(|row| row.report(button.label().unwrap_or_default().to_string()));
        });
        row
    }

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
        row.describe();
        row
    }
}
