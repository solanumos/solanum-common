use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{BESIDE, Control, Row};
use crate::look::{Hint, Weakly, across, caption, press, said};
use crate::words::t;

const LONGEST: i32 = 20;
const LEAST: i32 = 12;

struct Choice {
    menu: gtk::DropDown,
    values: RefCell<Vec<String>>,
    labels: RefCell<Vec<String>>,
    blank: Cell<bool>,
}

impl Choice {
    fn skip(&self) -> usize {
        usize::from(self.blank.get())
    }

    fn at(&self, value: &str) -> Option<u32> {
        let skip = self.skip();
        let values = self.values.borrow();
        let at = values.iter().skip(skip).position(|each| each == value)?;
        u32::try_from(at + skip).ok()
    }

    fn picked(&self) -> bool {
        !self.blank.get() || self.menu.selected() != 0
    }

    fn fill(&self, choices: &[(&str, &str)], value: Option<&str>, other: &str) -> bool {
        let kept = value.is_some_and(|value| choices.iter().any(|(each, _)| *each == value));
        let unset = match other {
            "" => t("Not set", &[]),
            other => other.to_string(),
        };
        let all: Vec<(&str, &str)> = (!kept)
            .then_some(("", unset.as_str()))
            .into_iter()
            .chain(choices.iter().copied())
            .collect();
        let labels: Vec<&str> = all.iter().map(|(_, label)| *label).collect();
        self.values
            .replace(all.iter().map(|(value, _)| value.to_string()).collect());
        self.labels
            .replace(labels.iter().map(|label| label.to_string()).collect());
        self.blank.set(!kept);
        if let Some(list) = self.menu.model().and_downcast::<gtk::StringList>() {
            list.splice(0, list.n_items(), &labels);
        }
        let at = value.filter(|_| kept).and_then(|value| self.at(value));
        self.menu.set_selected(at.unwrap_or(0));
        kept
    }

    fn refill(&self, value: &str) {
        let real: Vec<(String, String)> = {
            let values = self.values.borrow();
            let labels = self.labels.borrow();
            let pairs = values.iter().cloned().zip(labels.iter().cloned());
            pairs.skip(self.skip()).collect()
        };
        let pairs: Vec<(&str, &str)> = real
            .iter()
            .map(|(value, label)| (value.as_str(), label.as_str()))
            .collect();
        self.fill(&pairs, Some(value), value);
    }

    fn show(&self, short: &gtk::SignalListItemFactory) {
        let whole = self.menu.factory();
        self.menu.set_list_factory(whole.as_ref());
        self.menu.set_factory(Some(short));
    }
}

impl Control for Choice {
    fn set(&self, value: &str) -> Option<String> {
        match self.at(value).filter(|_| !self.blank.get()) {
            Some(at) => self.menu.set_selected(at),
            None => self.refill(value),
        }
        Some(value.to_string())
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        said(&[("Left Right", "change"), ("Enter", "choose")])
    }

    fn activate(&self, _: &Row) {
        let button = self.menu.first_child();
        let button = button.filter(|button| button.is::<gtk::ToggleButton>());
        press(&button.unwrap_or_else(|| self.menu.clone().upcast()));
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
            .unwrap_or_else(|| value.to_string())
    }

    fn told(&self) -> String {
        let labels = self.labels.borrow();
        let picked = labels.get(self.menu.selected() as usize);
        picked.cloned().unwrap_or_default()
    }

    fn sentence(&self) -> i32 {
        BESIDE
    }

    fn dress(&self) {
        self.show(&cut(false));
    }

    fn slim(&self, _: &Row, _: &gtk::Widget) {
        self.show(&cut(true));
    }
}

fn cut(roomy: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let label = caption("", "choice");
        label.set_wrap(false);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(if roomy { -1 } else { LONGEST });
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&label));
        }
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let words = item.item().and_downcast::<gtk::StringObject>();
        let label = item.child().and_downcast::<gtk::Label>();
        if let (Some(words), Some(label)) = (words, label) {
            let words = words.string();
            if roomy {
                let long = words.chars().count() > LONGEST as usize;
                let (cut, least) = match long {
                    true => (gtk::pango::EllipsizeMode::End, LEAST),
                    false => (gtk::pango::EllipsizeMode::None, -1),
                };
                label.set_ellipsize(cut);
                label.set_width_chars(least);
            }
            label.set_text(&words);
        }
    });
    factory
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
        choice.fill(choices, Some(value), value);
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
                if row.state().quiet.get() {
                    return;
                }
                let (mut value, mut picked, mut blank) = (None, true, false);
                row.with::<Choice>(|choice| {
                    picked = choice.picked();
                    blank = choice.blank.get();
                    value = choice
                        .values
                        .borrow()
                        .get(menu.selected() as usize)
                        .cloned();
                });
                match value {
                    Some(_) if !picked => row.unpick(),
                    Some(value) if !blank && value == row.value() => {}
                    Some(value) => {
                        row.report(value);
                        row.settle();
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
        row.describe();
        row
    }

    pub fn choices(&self, choices: &[(&str, &str)]) -> bool {
        let value = self.value();
        let mut kept = true;
        self.with::<Choice>(|choice| {
            let picked = choice.picked().then_some(value.as_str());
            kept = self.quietly(|| choice.fill(choices, picked, ""));
            let left = if kept { value.clone() } else { String::new() };
            self.state().value.replace(left);
        });
        self.describe();
        kept
    }

    fn unpick(&self) {
        let value = self.value();
        self.with::<Choice>(|choice| {
            let at = choice.at(&value).unwrap_or(0);
            self.quietly(|| choice.menu.set_selected(at));
        });
    }

    fn settle(&self) {
        let mut blank = false;
        self.with::<Choice>(|choice| blank = choice.blank.get());
        if !blank {
            return;
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            weak.with(|row| {
                let value = row.value();
                row.with::<Choice>(|choice| {
                    if choice.blank.get() && choice.picked() {
                        row.quietly(|| choice.refill(&value));
                    }
                })
            })
        });
    }
}
