use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::look::row::Row;
use crate::look::{caption, put};

#[derive(Clone, Default)]
pub struct Heading {
    text: String,
    help: String,
    whose: String,
    large: bool,
    row: Option<Row>,
}

impl Heading {
    pub fn new(text: &str) -> Heading {
        Heading {
            text: text.to_string(),
            ..Heading::default()
        }
    }

    pub fn help(mut self, text: &str) -> Heading {
        self.help = text.to_string();
        self
    }

    pub fn whose(mut self, word: &str) -> Heading {
        self.whose = word.to_string();
        self
    }

    pub fn large(mut self) -> Heading {
        self.large = true;
        self
    }

    pub(super) fn parts(self, apart: bool) -> (Place, Option<Row>) {
        let named = apart || !self.text.is_empty() || self.row.is_some();
        if let Some(row) = self.row.as_ref().filter(|_| self.large) {
            row.add_css_class("large");
        }
        let group = named.then(|| {
            Rc::new(Group {
                text: self.text,
                help: self.help,
                whose: self.whose,
                large: self.large,
                headed: self.row.is_some(),
            })
        });
        let place = Place {
            group,
            ways: Rc::default(),
        };
        (place, self.row)
    }
}

impl From<&str> for Heading {
    fn from(text: &str) -> Heading {
        Heading::new(text)
    }
}

impl From<&String> for Heading {
    fn from(text: &String) -> Heading {
        Heading::new(text)
    }
}

impl From<&Row> for Heading {
    fn from(row: &Row) -> Heading {
        Heading {
            text: row.label(),
            row: Some(row.clone()),
            ..Heading::default()
        }
    }
}

pub(in crate::look) struct Group {
    text: String,
    help: String,
    whose: String,
    large: bool,
    headed: bool,
}

#[derive(Default)]
struct Ways {
    lined: Cell<bool>,
    marked: Cell<bool>,
    used: Cell<bool>,
}

#[derive(Clone, Default)]
pub(in crate::look) struct Place {
    group: Option<Rc<Group>>,
    ways: Rc<Ways>,
}

impl Place {
    pub(super) fn text(&self) -> Option<&str> {
        self.group.as_ref().map(|group| group.text.as_str())
    }

    pub(super) fn headed(&self) -> bool {
        self.group.as_ref().is_some_and(|group| group.headed)
    }

    pub(super) fn same(&self, other: &Place) -> bool {
        match (&self.group, &other.group) {
            (Some(mine), Some(other)) => Rc::ptr_eq(mine, other),
            (mine, other) => mine.is_none() && other.is_none(),
        }
    }

    fn lined(&self, other: &Place) -> bool {
        self.ways.lined.get() && Rc::ptr_eq(&self.ways, &other.ways)
    }

    pub(in crate::look) fn whose(&self) -> String {
        let group = self.group.as_ref();
        group.map_or_else(String::new, |group| group.whose.clone())
    }

    pub(in crate::look) fn marked(&self) -> bool {
        self.ways.marked.get()
    }

    pub(super) fn used(&self) {
        self.ways.used.set(true);
    }

    fn fresh(&mut self) -> &Ways {
        if self.ways.used.get() {
            let ways = Ways::default();
            ways.lined.set(self.ways.lined.get());
            ways.marked.set(self.ways.marked.get());
            self.ways = Rc::new(ways);
        }
        &self.ways
    }

    pub(super) fn lines(&mut self, lined: bool) {
        self.fresh().lined.set(lined);
    }

    pub(super) fn marks(&mut self, marked: bool) {
        self.fresh().marked.set(marked);
    }
}

fn gap(close: bool) -> gtk::Box {
    let gap = gtk::Box::new(gtk::Orientation::Vertical, 0);
    gap.add_css_class("gap");
    if close {
        gap.add_css_class("close");
    }
    gap
}

fn told(text: &str, help: &str, whose: &str) -> gtk::Box {
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_hexpand(true);
    words.append(&caption(text, "heading"));
    if !help.is_empty() {
        let label = caption("", "help");
        put(&label, help);
        words.append(&label);
    }
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    root.add_css_class("heading");
    root.append(&words);
    if !whose.is_empty() {
        let word = caption(whose, "word");
        word.add_css_class("whose");
        word.set_wrap(false);
        word.set_valign(gtk::Align::Start);
        root.append(&word);
    }
    root
}

pub(super) fn head(row: &Row, before: Option<&Row>, among: Option<&str>) {
    let mine = row.placed();
    let other = before.map(Row::placed);
    let first = other.as_ref().is_none_or(|other| !mine.same(other));
    let follows = other.is_some_and(|other| mine.lined(&other));
    let ruled = follows && !first && among.is_none() && !before.is_some_and(Row::heads);
    row.rule(ruled);
    if !first {
        row.set_header(gtk::Widget::NONE);
        return;
    }
    let text = match (mine.text(), among) {
        (Some(text), Some(page)) => format!("{page} / {text}"),
        (text, page) => text.or(page).unwrap_or_default().to_string(),
    };
    let group = mine.group.as_ref().filter(|_| among.is_none());
    let (help, whose) = group.map_or(("", ""), |group| {
        (group.help.as_str(), group.whose.as_str())
    });
    let headed = among.is_none() && mine.headed();
    let name = [&text, help, whose, &before.is_some().to_string()].join("\n");
    let kept = row.header().is_some_and(|head| head.widget_name() == name);
    if kept && !headed {
        return;
    }
    let header = if headed || text.is_empty() {
        gap(headed && row.heads())
    } else {
        told(&text, help, whose)
    };
    if before.is_none() {
        header.add_css_class("first");
    }
    if group.is_some_and(|group| group.large) {
        header.add_css_class("large");
    }
    header.set_widget_name(&name);
    row.set_header(Some(&header));
}
