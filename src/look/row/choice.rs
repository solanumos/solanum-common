use gtk::gdk;
use gtk::prelude::*;
use gtk4 as gtk;

use super::{Control, Row};
use crate::look::{Hint, Weakly, across, said};

struct Choice {
    menu: gtk::DropDown,
    values: Vec<String>,
    labels: Vec<String>,
}

impl Choice {
    fn at(&self, value: &str) -> Option<u32> {
        let at = self.values.iter().position(|each| each == value)?;
        u32::try_from(at).ok()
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
        let count = i64::try_from(self.values.len())
            .ok()
            .filter(|count| *count > 0);
        let (Some(direction), Some(count)) = (across(key), count) else {
            return false;
        };
        let at = self.menu.selected();
        let next = if at == gtk::INVALID_LIST_POSITION {
            0
        } else {
            (i64::from(at) + i64::from(direction)).rem_euclid(count)
        };
        self.menu.set_selected(next as u32);
        true
    }

    fn spoken(&self, value: &str) -> String {
        self.at(value)
            .and_then(|at| self.labels.get(at as usize))
            .cloned()
            .unwrap_or_default()
    }
}

impl Row {
    pub fn choice(label: &str, choices: &[(&str, &str)], value: &str) -> Row {
        let labels: Vec<String> = choices.iter().map(|(_, label)| label.to_string()).collect();
        let values: Vec<String> = choices.iter().map(|(value, _)| value.to_string()).collect();
        let menu =
            gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        let choice = Choice {
            menu: menu.clone(),
            values: values.clone(),
            labels,
        };
        menu.set_selected(choice.at(value).unwrap_or(gtk::INVALID_LIST_POSITION));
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
            if let Some(value) = values.get(menu.selected() as usize) {
                weak.with(|row| row.report(value.clone()));
            }
        });
        let popover = std::iter::successors(menu.first_child(), |child| child.next_sibling())
            .find_map(|child| child.downcast::<gtk::Popover>().ok());
        if let Some(popover) = popover {
            row.hold(&popover);
        }
        row
    }
}
