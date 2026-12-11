use std::cell::RefCell;

use gtk::prelude::*;
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, caption};

struct Arrange {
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

    fn chips(&self) {
        let parts = self.parts.borrow();
        for ((_, strip), names) in self.lines.iter().zip(parts.iter()) {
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
        row.with(|arrange: &Arrange| arrange.chips());
        row
    }
}
