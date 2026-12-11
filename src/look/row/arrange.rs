use std::cell::RefCell;

use gtk::prelude::*;
use gtk::{gio, glib};
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, caption};
use crate::words::t;

struct Arrange {
    row: glib::WeakRef<Row>,
    lines: Vec<(String, gtk::Box)>,
    names: Vec<(String, String)>,
    parts: RefCell<Vec<Vec<String>>>,
    rest: RefCell<String>,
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

impl Arrange {
    fn label(&self, name: &str) -> String {
        let found = self.names.iter().find(|(each, _)| each == name);
        found.map_or_else(|| name.to_string(), |(_, label)| label.clone())
    }

    fn value(&self) -> String {
        let parts = self.parts.borrow();
        let lines: Vec<String> = parts.iter().map(|names| names.join(" ")).collect();
        lines.join("|") + &self.rest.borrow()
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
            for name in names {
                let chip = gtk::Button::builder()
                    .label(self.label(name))
                    .focusable(false)
                    .build();
                chip.add_css_class("name");
                strip.append(&chip);
            }
            strip.append(&self.adder(line, &placed));
        }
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

    fn add(&self, line: usize, name: &str) {
        let mut next = self.parts.borrow().clone();
        let Some(names) = next.get_mut(line) else {
            return;
        };
        names.push(name.to_string());
        self.save(next);
        if let Some(row) = self.row.upgrade() {
            row.grab_focus();
        }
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
        Vec::new()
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
