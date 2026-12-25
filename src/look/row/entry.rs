use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{BESIDE, Control, Row};
use crate::look::password::Password;
use crate::look::{Hint, Weakly, said};
use crate::words::t;

const DAY: i32 = 24 * 60;
const LONGEST: i32 = 22;
const ROOM: i32 = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Time,
    Text,
    Password,
}

struct Field {
    kind: Kind,
    field: gtk::Editable,
    secret: Option<Password>,
}

fn minutes(text: &str) -> Option<i32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(hours) || hours.len() > 2 || minutes.len() != 2 || !digits(minutes) {
        return None;
    }
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

fn clock(minutes: i32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn quarter(text: &str, fallback: &str, direction: i32) -> String {
    let now = minutes(text)
        .or_else(|| minutes(fallback))
        .unwrap_or(7 * 60);
    let next = if direction > 0 {
        (now / 15 + 1) * 15
    } else {
        ((now + 14) / 15 - 1) * 15
    };
    clock(next.rem_euclid(DAY))
}

impl Field {
    fn editing(&self, row: &Row, key: gdk::Key) -> bool {
        match key {
            gdk::Key::Escape => {
                self.restore(row);
                row.grab_focus();
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => self.typed(row),
            gdk::Key::Up | gdk::Key::Down if self.kind == Kind::Time => {
                let direction = if key == gdk::Key::Up { 1 } else { -1 };
                self.field
                    .set_text(&quarter(&self.field.text(), &row.value(), direction));
                self.field.set_position(-1);
            }
            _ => return false,
        }
        true
    }

    fn typed(&self, row: &Row) {
        let shown = || self.field.text().to_string();
        let text = self.secret.as_ref().map_or_else(shown, Password::text);
        match self.kind {
            Kind::Time => {
                let text = minutes(&text).map_or(text, clock);
                self.field.set_text(&text);
                row.report(text);
            }
            Kind::Text => row.report(text),
            Kind::Password => {
                self.secret.iter().for_each(Password::clear);
                row.tell(&text);
            }
        }
        row.grab_focus();
    }

    fn restore(&self, row: &Row) {
        self.secret.iter().for_each(Password::clear);
        let value = row.value();
        if self.field.text() != value {
            self.field.set_text(&value);
        }
    }

    fn again(&self, typed: &str) {
        self.field.set_text(typed);
        self.field.grab_focus();
        self.field.set_position(-1);
    }
}

impl Control for Field {
    fn set(&self, value: &str) -> Option<String> {
        let value = match self.kind {
            Kind::Time => clock(minutes(value)?),
            Kind::Text => value.to_string(),
            Kind::Password => return None,
        };
        self.field.set_text(&value);
        Some(value)
    }

    fn hints(&self, editing: bool) -> Vec<Hint> {
        match (editing, self.kind) {
            (false, _) => said(&[("Enter", "edit")]),
            (true, Kind::Time) => said(&[
                ("Up Down", "15 minutes"),
                ("Enter", "save"),
                ("Esc", "cancel"),
            ]),
            (true, _) => said(&[("Enter", "save"), ("Esc", "cancel")]),
        }
    }

    fn activate(&self, _: &Row) {
        self.field.grab_focus();
    }

    fn spoken(&self, value: &str) -> String {
        match self.kind {
            Kind::Password => t("Taken", &[]),
            _ => value.to_string(),
        }
    }

    fn sentence(&self) -> i32 {
        BESIDE
    }

    fn dress(&self) {
        if self.kind != Kind::Time {
            self.field.set_max_width_chars(LONGEST);
        }
    }

    fn slim(&self, _: &Row, _: &gtk::Widget) {
        if self.kind != Kind::Time {
            self.field.set_width_chars(1);
            self.field.set_max_width_chars(1);
            self.field.set_width_request(ROOM);
        }
    }
}

impl Row {
    fn field(
        label: &str,
        kind: Kind,
        value: &str,
        field: &impl IsA<gtk::Editable>,
        secret: Option<Password>,
    ) -> Row {
        let field = field.upcast_ref::<gtk::Editable>();
        field.set_text(value);
        let class = match kind {
            Kind::Time => "time",
            Kind::Text => "text",
            Kind::Password => "password",
        };
        let control = Field {
            kind,
            field: field.clone(),
            secret,
        };
        let row = Row::build(
            label,
            class,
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

    pub fn time(label: &str, value: &str) -> Row {
        let entry = gtk::Entry::builder()
            .width_chars(5)
            .max_width_chars(5)
            .placeholder_text("07:00")
            .build();
        Row::field(label, Kind::Time, value, &entry, None)
    }

    pub fn text(label: &str, value: &str) -> Row {
        let entry = gtk::Entry::builder()
            .width_chars(12)
            .max_width_chars(24)
            .placeholder_text(t("Not set", &[]))
            .build();
        Row::field(label, Kind::Text, value, &entry, None)
    }

    pub fn refuse(&self, kept: &str) {
        let typed = self.state().value.replace(kept.to_string());
        self.describe();
        self.with(|field: &Field| field.restore(self));
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let here = weak.upgrade().filter(|row| row.is_focus());
            if let Some(row) = here {
                row.with(|field: &Field| field.again(&typed));
            }
        });
    }

    pub fn hint(self, words: &str) -> Row {
        self.with(|field: &Field| {
            if let Some(entry) = field.field.downcast_ref::<gtk::Entry>() {
                entry.set_placeholder_text(Some(words));
            }
        });
        self
    }

    pub fn secret(&self) -> Option<Password> {
        let mut secret = None;
        self.with(|field: &Field| secret = field.secret.clone());
        secret
    }

    pub fn password(label: &str) -> Row {
        let secret = Password::new(label);
        let entry = secret.field().clone();
        entry.set_width_chars(12);
        entry.set_max_width_chars(24);
        Row::field(label, Kind::Password, "", &entry, Some(secret))
    }
}
