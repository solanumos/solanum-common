use gtk::prelude::*;
use gtk4 as gtk;

use super::Frame;
use crate::look::row::Row;
use crate::look::{Hint, caption, said};

impl Frame {
    pub fn hints(&self, widget: &impl IsA<gtk::Widget>, pairs: &[(&str, &str)]) {
        let pairs = pairs
            .iter()
            .map(|(keys, word)| (keys.to_string(), word.to_string()));
        let mut told = self.inner.told.borrow_mut();
        told.retain(|(widget, _)| widget.upgrade().is_some());
        told.push((
            widget.upcast_ref::<gtk::Widget>().downgrade(),
            pairs.collect(),
        ));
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
        }
        let typing = focus
            .as_ref()
            .is_some_and(|focus| focus.is::<gtk::Editable>());
        let mut pairs = match (&row, focus.as_ref().and_then(|focus| self.own(focus))) {
            (Some(row), _) if typing => return self.tell(&row.hints(true)),
            (_, Some(own)) => own,
            (Some(row), None) => [said(&[("Up Down", "move")]), row.hints(false)].concat(),
            (None, None) if listing => said(&[("Up Down", "pages"), ("Enter", "open")]),
            (None, None) => Vec::new(),
        };
        let tab = if listing { "rows" } else { "next" };
        let esc = if searching { "clear" } else { "close" };
        pairs.extend(said(&[("Tab", tab), ("", "type to search"), ("Esc", esc)]));
        self.tell(&pairs);
    }

    fn tell(&self, pairs: &[Hint]) {
        let hints = &self.inner.hints;
        hints.remove_all();
        for (keys, word) in pairs {
            let pair = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            for key in keys.split_whitespace() {
                let cap = caption(key, "key");
                cap.set_wrap(false);
                pair.append(&cap);
            }
            let said = caption(word, "hint");
            said.set_wrap(false);
            pair.append(&said);
            hints.append(&pair);
        }
    }
}
