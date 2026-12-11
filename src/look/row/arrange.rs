use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, across, caption, down, said};
use crate::words::t;

struct Arrange {
    row: glib::WeakRef<Row>,
    lines: Vec<(String, gtk::Box)>,
    names: Vec<(String, String)>,
    parts: RefCell<Vec<Vec<String>>>,
    rest: RefCell<String>,
    line: Cell<usize>,
    at: Cell<usize>,
}

fn split(value: &str, count: usize) -> (Vec<Vec<String>>, String) {
    let mut pieces = value.splitn(count + 1, '|');
    let mut parts: Vec<Vec<String>> = pieces
        .by_ref()
        .take(count)
        .map(|piece| piece.split_whitespace().map(String::from).collect())
        .collect();
    parts.resize(count, Vec::new());
    (
        parts,
        pieces
            .next()
            .map(|rest| format!("|{rest}"))
            .unwrap_or_default(),
    )
}

fn named(widget: &gtk::Widget) {
    for child in std::iter::successors(widget.first_child(), |child| child.next_sibling()) {
        if child.accessible_role() == gtk::AccessibleRole::MenuItem
            && child.find_property("text").is_some()
        {
            let text: Option<String> = child.property("text");
            child.reset_relation(gtk::AccessibleRelation::LabelledBy);
            child.update_property(&[gtk::accessible::Property::Label(&text.unwrap_or_default())]);
        }
        named(&child);
    }
}

fn step(from: usize, direction: i32, count: usize) -> Option<usize> {
    from.checked_add_signed(direction as isize)
        .filter(|to| *to < count)
}

impl Arrange {
    fn label(&self, name: &str) -> String {
        let found = self.names.iter().find(|(each, _)| each == name);
        found.map_or_else(|| name.to_string(), |(_, label)| label.clone())
    }

    fn spot(&self) -> usize {
        self.at
            .get()
            .min(self.parts.borrow()[self.line.get()].len())
    }

    fn adding(&self) -> bool {
        self.spot() == self.parts.borrow()[self.line.get()].len()
    }

    fn value(&self) -> String {
        let parts = self.parts.borrow();
        let lines: Vec<String> = parts.iter().map(|names| names.join(" ")).collect();
        lines.join("|") + &self.rest.borrow()
    }

    fn place(&self) -> String {
        let parts = self.parts.borrow();
        let (line, spot) = (self.line.get(), self.spot());
        let names = &parts[line];
        let what = names
            .get(spot)
            .map_or_else(|| t("Add", &[]), |name| self.label(name));
        let (place, count) = (spot + 1, names.len() + 1);
        t(
            "%s, %s of %s, %s",
            &[&what, &place, &count, &self.lines[line].0],
        )
    }

    fn save(&self, next: Vec<Vec<String>>) {
        self.parts.replace(next);
        self.chips();
        if let Some(row) = self.row.upgrade() {
            row.report(self.value());
        }
    }

    fn chips(&self) {
        let parts = self.parts.borrow();
        let placed = parts.concat();
        for (line, ((_, strip), names)) in self.lines.iter().zip(parts.iter()).enumerate() {
            while let Some(child) = strip.first_child() {
                strip.remove(&child);
            }
            for (at, name) in names.iter().enumerate() {
                let chip = gtk::Button::builder()
                    .label(self.label(name))
                    .focusable(false)
                    .build();
                chip.add_css_class("name");
                let weak = self.row.clone();
                chip.connect_clicked(move |_| {
                    weak.with(|row| row.with(|arrange: &Arrange| arrange.go(line, at)));
                });
                strip.append(&chip);
            }
            strip.append(&self.adder(line, &placed));
        }
        drop(parts);
        self.point();
    }

    fn adder(&self, line: usize, placed: &[String]) -> gtk::MenuButton {
        let menu = gio::Menu::new();
        for (name, label) in self.names.iter().filter(|(name, _)| !placed.contains(name)) {
            let item = gio::MenuItem::new(Some(label), None);
            let target = (line as u32, name.as_str()).to_variant();
            item.set_action_and_target_value(Some("arrange.add"), Some(&target));
            menu.append_item(&item);
        }
        let adder = gtk::MenuButton::builder()
            .label(t("Add", &[]))
            .menu_model(&menu)
            .sensitive(menu.n_items() > 0)
            .focusable(false)
            .build();
        adder.add_css_class("add");
        if let (Some(row), Some(popover)) = (self.row.upgrade(), adder.popover()) {
            popover.connect_map(|popover| named(popover.upcast_ref()));
            row.hold(&popover);
        }
        adder
    }

    fn point(&self) {
        let (line, spot) = (self.line.get(), self.spot());
        for (index, (_, strip)) in self.lines.iter().enumerate() {
            let chips = std::iter::successors(strip.first_child(), |chip| chip.next_sibling());
            for (at, chip) in chips.enumerate() {
                if (index, at) == (line, spot) {
                    chip.add_css_class("cursor");
                } else {
                    chip.remove_css_class("cursor");
                }
            }
        }
    }

    fn go(&self, line: usize, at: usize) {
        self.line.set(line);
        self.at.set(at);
        self.point();
        if let Some(row) = self.row.upgrade() {
            row.grab_focus();
            row.say(&self.place());
        }
    }

    fn add(&self, line: usize, name: &str) {
        let mut next = self.parts.borrow().clone();
        let Some(names) = next.get_mut(line) else {
            return;
        };
        names.push(name.to_string());
        self.line.set(line);
        self.at.set(names.len() - 1);
        self.save(next);
        if let Some(row) = self.row.upgrade() {
            row.grab_focus();
        }
    }

    fn nudge(&self, side: Option<i32>, upright: Option<i32>) {
        let (line, spot) = (self.line.get(), self.spot());
        let mut next = self.parts.borrow().clone();
        if let Some(to) = side.and_then(|direction| step(spot, direction, next[line].len())) {
            next[line].swap(spot, to);
            self.at.set(to);
        } else if let Some(to) = upright.and_then(|direction| step(line, direction, next.len())) {
            let name = next[line].remove(spot);
            let place = spot.min(next[to].len());
            next[to].insert(place, name);
            self.line.set(to);
            self.at.set(place);
        } else {
            return;
        }
        self.save(next);
    }
}

impl Control for Arrange {
    fn set(&self, value: &str) -> Option<String> {
        let (parts, rest) = split(value, self.lines.len());
        self.parts.replace(parts);
        self.rest.replace(rest);
        self.chips();
        Some(self.value())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        if self.adding() {
            said(&[("Left Right", "move"), ("Enter", "add one")])
        } else {
            said(&[
                ("Left Right", "move"),
                ("Shift Arrows", "move it"),
                ("Delete", "take it off"),
            ])
        }
    }

    fn activate(&self, row: &Row) {
        let strip = &self.lines[self.line.get()].1;
        match strip.last_child().and_downcast::<gtk::MenuButton>() {
            _ if !self.adding() => {}
            Some(adder) if adder.is_sensitive() => adder.popup(),
            _ => row.say(&t("Every one is placed", &[])),
        }
    }

    fn key(&self, row: &Row, key: gdk::Key, shift: bool) -> bool {
        if matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete) {
            if !self.adding() {
                let mut next = self.parts.borrow().clone();
                next[self.line.get()].remove(self.spot());
                self.save(next);
            }
            return true;
        }
        let (side, upright) = (across(key), down(key));
        if shift && !self.adding() && (side.is_some() || upright.is_some()) {
            self.nudge(side, upright);
            return true;
        }
        if let Some(direction) = side {
            let count = self.parts.borrow()[self.line.get()].len() + 1;
            let at = (self.spot() as i32 + direction).rem_euclid(count as i32);
            self.at.set(at as usize);
        } else if let Some(to) =
            upright.and_then(|direction| step(self.line.get(), direction, self.lines.len()))
        {
            self.line.set(to);
        } else {
            return false;
        }
        self.point();
        row.say(&self.place());
        true
    }

    fn spoken(&self, _: &str) -> String {
        self.place()
    }
}

impl Row {
    pub fn arrange(label: &str, lines: &[&str], names: &[(&str, &str)], value: &str) -> Row {
        let lines = if lines.is_empty() { &[""][..] } else { lines };
        let below = gtk::Box::new(gtk::Orientation::Vertical, 8);
        below.add_css_class("lines");
        let lines: Vec<(String, gtk::Box)> = lines
            .iter()
            .map(|name| {
                let (line, strip) = (
                    gtk::Box::new(gtk::Orientation::Horizontal, 16),
                    gtk::Box::new(gtk::Orientation::Horizontal, 8),
                );
                let heading = caption(name, "heading");
                heading.set_wrap(false);
                line.append(&heading);
                line.append(&strip);
                below.append(&line);
                (name.to_string(), strip)
            })
            .collect();
        let (parts, rest) = split(value, lines.len());
        let arrange = Arrange {
            row: glib::WeakRef::new(),
            lines,
            names: names
                .iter()
                .map(|(name, label)| (name.to_string(), label.to_string()))
                .collect(),
            parts: RefCell::new(parts),
            rest: RefCell::new(rest),
            line: Cell::new(0),
            at: Cell::new(0),
        };
        let row = Row::build(label, "arrange", arrange.value(), arrange, &[]);
        row.below(&below);
        let add = gio::SimpleAction::new("add", Some(&<(u32, String)>::static_variant_type()));
        let weak = row.downgrade();
        add.connect_activate(move |_, target| {
            let Some((line, name)) = target.and_then(|target| target.get::<(u32, String)>()) else {
                return;
            };
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                weak.with(|row| row.with(|arrange: &Arrange| arrange.add(line as usize, &name)));
            });
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&add);
        row.insert_action_group("arrange", Some(&actions));
        row.with(|arrange: &Arrange| {
            arrange.row.set(Some(&row));
            arrange.chips();
        });
        row
    }
}
