use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, said};

struct Field {
    field: gtk::Editable,
}

impl Field {
    fn editing(&self, row: &Row, key: gdk::Key) -> bool {
        match key {
            gdk::Key::Escape => {
                self.restore(row);
                row.grab_focus();
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => self.typed(row),
            _ => return false,
        }
        true
    }

    fn typed(&self, row: &Row) {
        let text = self.field.text().to_string();
        row.report(text);
        row.grab_focus();
    }

    fn restore(&self, row: &Row) {
        let value = row.value();
        if self.field.text() != value {
            self.field.set_text(&value);
        }
    }
}

impl Control for Field {
    fn set(&self, value: &str) -> Option<String> {
        let value = value.to_string();
        self.field.set_text(&value);
        Some(value)
    }

    fn hints(&self, editing: bool) -> Vec<Hint> {
        if editing {
            said(&[("Enter", "save"), ("Esc", "cancel")])
        } else {
            said(&[("Enter", "edit")])
        }
    }

    fn activate(&self, _: &Row) {
        self.field.grab_focus();
    }
}

impl Row {
    fn field(label: &str, value: &str, field: &impl IsA<gtk::Editable>) -> Row {
        let field = field.upcast_ref::<gtk::Editable>();
        field.set_text(value);
        let control = Field {
            field: field.clone(),
        };
        let row = Row::build(
            label,
            "text",
            value.to_string(),
            control,
            &[field.upcast_ref()],
        );
        row.labels(field);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = row.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let mut done = false;
            weak.with(|row| row.with(|field: &Field| done = field.editing(&row, key)));
            glib::Propagation::from(done)
        });
        field.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let weak = row.downgrade();
        focus.connect_leave(move |_| {
            weak.with(|row| row.with(|field: &Field| field.restore(&row)));
        });
        field.add_controller(focus);
        row
    }

    pub fn text(label: &str, value: &str) -> Row {
        let entry = gtk::Entry::builder()
            .width_chars(12)
            .max_width_chars(24)
            .build();
        Row::field(label, value, &entry)
    }
}
