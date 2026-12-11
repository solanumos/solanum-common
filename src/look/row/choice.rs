use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, across, said};

struct Choice {
    menu: gtk::DropDown,
    values: RefCell<Vec<String>>,
    labels: RefCell<Vec<String>>,
    blank: Cell<bool>,
}

impl Choice {
    fn at(&self, value: &str) -> Option<u32> {
        let at = self.values.borrow().iter().position(|each| each == value)?;
        u32::try_from(at).ok()
    }

    fn fill(&self, choices: &[(&str, &str)], value: &str) -> bool {
        let kept = choices.iter().any(|(each, _)| *each == value);
        let all: Vec<(&str, &str)> = (!kept)
            .then_some(("", ""))
            .into_iter()
            .chain(choices.iter().copied())
            .collect();
        let labels: Vec<&str> = all.iter().map(|(_, label)| *label).collect();
        self.values
            .replace(all.iter().map(|(value, _)| value.to_string()).collect());
        self.labels
            .replace(labels.iter().map(|label| label.to_string()).collect());
        self.blank.set(!kept);
        self.menu.set_model(Some(&gtk::StringList::new(&labels)));
        self.menu
            .set_selected(self.at(if kept { value } else { "" }).unwrap_or(0));
        kept
    }

    fn real(&self) -> Vec<(String, String)> {
        let skip = usize::from(self.blank.get());
        let values = self.values.borrow();
        let labels = self.labels.borrow();
        values
            .iter()
            .cloned()
            .zip(labels.iter().cloned())
            .skip(skip)
            .collect()
    }
}

impl Control for Choice {
    fn set(&self, value: &str) -> Option<String> {
        self.menu.set_selected(self.at(value)?);
        Some(value.to_string())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        said(&[("Left Right", "change"), ("Enter", "choose")])
    }

    fn activate(&self, _: &Row) {
        self.menu.activate();
    }

    fn key(&self, _: &Row, key: gdk::Key, _: bool) -> bool {
        let skip = i64::from(self.blank.get());
        let count = i64::try_from(self.values.borrow().len())
            .ok()
            .map(|count| count - skip)
            .filter(|count| *count > 0);
        let (Some(direction), Some(count)) = (across(key), count) else {
            return false;
        };
        let at = i64::from(self.menu.selected()) - skip;
        let next = if (0..count).contains(&at) {
            (at + i64::from(direction)).rem_euclid(count)
        } else if direction > 0 {
            0
        } else {
            count - 1
        };
        self.menu.set_selected((next + skip) as u32);
        true
    }

    fn spoken(&self, value: &str) -> String {
        self.at(value)
            .and_then(|at| self.labels.borrow().get(at as usize).cloned())
            .unwrap_or_default()
    }
}

impl Row {
    pub fn choice(label: &str, choices: &[(&str, &str)], value: &str) -> Row {
        let menu = gtk::DropDown::from_strings(&[]);
        let choice = Choice {
            menu: menu.clone(),
            values: RefCell::default(),
            labels: RefCell::default(),
            blank: Cell::new(false),
        };
        let value = if choice.fill(choices, value) {
            value
        } else {
            ""
        };
        let row = Row::build(
            label,
            "choice",
            value.to_string(),
            choice,
            &[menu.upcast_ref()],
        );
        row.labels(&menu);
        let weak = row.downgrade();
        menu.connect_selected_notify(move |menu| {
            weak.with(|row| {
                let mut value = None;
                row.with::<Choice>(|choice| {
                    value = choice
                        .values
                        .borrow()
                        .get(menu.selected() as usize)
                        .cloned();
                });
                match value {
                    Some(value) if value.is_empty() => row.unpick(),
                    Some(value) => {
                        row.report(value);
                        row.unblank();
                    }
                    None => {}
                }
            })
        });
        let popover = std::iter::successors(menu.first_child(), |child| child.next_sibling())
            .find_map(|child| child.downcast::<gtk::Popover>().ok());
        if let Some(popover) = popover {
            row.hold(&popover);
        }
        row
    }

    pub fn choices(&self, choices: &[(&str, &str)]) -> bool {
        let value = self.value();
        let mut kept = true;
        self.with::<Choice>(|choice| {
            kept = self.quietly(|| choice.fill(choices, &value));
            let left = if kept { value.clone() } else { String::new() };
            self.state().value.replace(left);
        });
        kept
    }

    fn unpick(&self) {
        let value = self.value();
        self.with::<Choice>(|choice| {
            let at = choice.at(&value).unwrap_or(0);
            self.quietly(|| choice.menu.set_selected(at));
        });
    }

    fn unblank(&self) {
        let mut blank = false;
        self.with::<Choice>(|choice| blank = choice.blank.get());
        if !blank {
            return;
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            weak.with(|row| {
                row.with::<Choice>(|choice| {
                    let real = choice.real();
                    let pairs: Vec<(&str, &str)> = real
                        .iter()
                        .map(|(value, label)| (value.as_str(), label.as_str()))
                        .collect();
                    row.quietly(|| choice.fill(&pairs, &row.value()));
                })
            })
        });
    }
}
