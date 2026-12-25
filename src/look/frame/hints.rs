use gtk::prelude::*;
use gtk4 as gtk;

use super::Frame;
use crate::look::row::Row;
use crate::look::{Hint, said};

impl Frame {
    pub fn hints(&self, widget: &impl IsA<gtk::Widget>, pairs: &[(&str, &str)]) {
        let pairs = pairs
            .iter()
            .map(|(keys, word)| (keys.to_string(), word.to_string()));
        let widget = widget.upcast_ref::<gtk::Widget>();
        let mut told = self.inner.told.borrow_mut();
        told.retain(|(told, _)| told.upgrade().is_some_and(|told| told != *widget));
        told.push((widget.downgrade(), pairs.collect()));
        drop(told);
        self.retell();
    }

    fn own(&self, focus: &gtk::Widget) -> Option<Vec<Hint>> {
        let told = self.inner.told.borrow();
        let mut widget = Some(focus.clone());
        while let Some(each) = widget {
            let found = told
                .iter()
                .find(|(told, _)| told.upgrade().as_ref() == Some(&each));
            if let Some((_, pairs)) = found {
                return Some(pairs.clone());
            }
            widget = each.parent();
        }
        None
    }

    pub(super) fn retell(&self) {
        let inner = &self.inner;
        let focus = self.focused();
        let searching = !inner.query.borrow().is_empty();
        let listing = focus
            .as_ref()
            .is_some_and(|focus| focus.is_ancestor(&inner.sidebar));
        let row = focus
            .as_ref()
            .and_then(|focus| focus.ancestor(Row::static_type()))
            .and_downcast::<Row>();
        if let Some(row) = &row {
            inner.last.set(Some(row));
            inner.fresh.set(false);
        }
        let typing = focus
            .as_ref()
            .is_some_and(|focus| focus.is::<gtk::Editable>());
        let own = focus.as_ref().and_then(|focus| self.own(focus));
        let found = !self.rows().is_empty();
        if inner.plain {
            let pairs = match (&row, own) {
                (_, Some(own)) => own,
                (Some(row), None) if typing || inner.slim => row.hints(typing),
                (Some(row), None) => [said(&[("Up Down", "move")]), row.hints(false)].concat(),
                (None, None) if searching && found => {
                    said(&[("Down", "results"), ("Esc", "clear")])
                }
                (None, None) if searching => said(&[("Esc", "clear")]),
                (None, None) => Vec::new(),
            };
            let strip = inner.hints.widget();
            let kept = strip.get_visible() && found;
            strip.set_visible(!pairs.is_empty() || kept);
            self.tell(&pairs, &[]);
            return;
        }
        let pairs = match (&row, own) {
            (Some(row), _) if typing => return self.tell(&row.hints(true), &[]),
            (_, Some(own)) => own,
            (Some(row), None) => [said(&[("Up Down", "move")]), row.hints(false)].concat(),
            (None, None) if listing => said(&[("Up Down", "pages"), ("Enter", "open")]),
            (None, None) => Vec::new(),
        };
        let (sheet, pairs): (Vec<Hint>, Vec<Hint>) =
            pairs.into_iter().partition(|(keys, _)| keys == "?");
        let between = self.extras().is_some();
        let tab = match (listing, focus.is_some() && row.is_none() && searching) {
            (true, _) if found => "rows",
            (true, _) => "search",
            (_, true) if found => "results",
            _ if between => "next",
            _ => "pages",
        };
        let esc = if searching { "clear" } else { "close" };
        let always = [said(&[("Tab", tab)]), sheet, said(&[("Esc", esc)])].concat();
        self.tell(&pairs, &always);
    }

    fn tell(&self, own: &[Hint], always: &[Hint]) {
        fn pairs(all: &[Hint]) -> Vec<(&str, &str)> {
            all.iter()
                .map(|(keys, word)| (keys.as_str(), word.as_str()))
                .collect()
        }
        self.inner.hints.tell(&pairs(own), &pairs(always));
    }
}
