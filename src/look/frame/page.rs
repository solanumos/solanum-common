use std::cell::RefCell;
use std::rc::{Rc, Weak as Gone};

use gtk::prelude::*;
use gtk4 as gtk;

use super::heading::{Heading, Place, head};
use super::{Query, Weak};
use crate::look::row::Row;
use crate::look::{Weakly, caption};

#[derive(Clone)]
pub struct Page(pub(super) Rc<Sheet>);

#[derive(Clone, Default)]
pub struct WeakPage(Gone<Sheet>);

pub(super) struct Sheet {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) name: String,
    pub(super) help: String,
    pub(super) group: String,
    pub(super) entry: gtk::ListBoxRow,
    pub(super) section: gtk::Box,
    pub(super) title: gtk::Label,
    pub(super) list: gtk::ListBox,
    pub(super) extras: gtk::Box,
    next: RefCell<Place>,
    later: RefCell<Option<Later>>,
    plain: bool,
    slim: bool,
    frame: Weak,
}

struct Later {
    words: String,
    build: Box<dyn FnOnce(&Page)>,
}

fn above(row: &Row, before: Option<&Row>) {
    let mine = row.placed();
    let first = before.is_none_or(|before| !mine.same(&before.placed()));
    let named = |text: &&str| !text.is_empty() && !mine.headed();
    match mine.text().filter(named) {
        _ if !first => row.set_header(gtk::Widget::NONE),
        Some(text) => match row.header().and_downcast::<gtk::Label>() {
            Some(header) => header.set_text(text),
            None => row.set_header(Some(&caption(text, "heading"))),
        },
        None if before.is_some() => {
            let gap = gtk::Box::new(gtk::Orientation::Vertical, 0);
            gap.add_css_class("gap");
            row.set_header(Some(&gap));
        }
        None => row.set_header(gtk::Widget::NONE),
    }
}

impl Page {
    pub(super) fn new(
        frame: Weak,
        [id, label, help, group]: [&str; 4],
        query: Rc<RefCell<Query>>,
        [plain, slim]: [bool; 2],
    ) -> Page {
        let entry = gtk::ListBoxRow::new();
        let shown = caption(label, "page");
        shown.set_max_width_chars(24);
        entry.set_child(Some(&shown));
        entry.update_property(&[gtk::accessible::Property::Label(label)]);
        let title = caption(label, "heading");
        let list = gtk::ListBox::new();
        list.add_css_class("rows");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.update_property(&[gtk::accessible::Property::Label(label)]);
        list.connect_row_activated(|_, row| {
            if let Some(row) = row.downcast_ref::<Row>() {
                row.activated();
            }
        });
        let (asked, page_label) = (query.clone(), label.to_string());
        list.set_header_func(move |row, before| {
            let Some(row) = row.downcast_ref::<Row>() else {
                return;
            };
            let before = before.and_then(|before| before.downcast_ref::<Row>());
            if plain {
                above(row, before);
                return;
            }
            let among = (!asked.borrow().is_empty()).then_some(page_label.as_str());
            head(row, before, among);
        });
        let name = label.to_lowercase();
        let page_name = name.clone();
        list.set_filter_func(move |row| {
            let query = query.borrow();
            query.is_empty()
                || row
                    .downcast_ref::<Row>()
                    .is_none_or(|row| row.matches(&query, &page_name))
        });
        let extras = gtk::Box::new(gtk::Orientation::Vertical, 16);
        extras.add_css_class("extras");
        let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        section.append(&title);
        section.append(&list);
        section.append(&extras);
        Page(Rc::new(Sheet {
            id: id.to_string(),
            label: label.to_string(),
            name,
            help: help.to_string(),
            group: group.to_string(),
            entry,
            section,
            title,
            list,
            extras,
            next: RefCell::default(),
            later: RefCell::default(),
            plain,
            slim,
            frame,
        }))
    }

    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn downgrade(&self) -> WeakPage {
        WeakPage(Rc::downgrade(&self.0))
    }

    pub fn add(&self, row: &Row) {
        let place = self.0.next.borrow().clone();
        if !row.heads() {
            place.used();
        }
        self.settle(row, place);
        self.0.list.append(row);
        self.0.frame.with(|frame| frame.refresh());
    }

    fn settle(&self, row: &Row, place: Place) {
        row.set_header(gtk::Widget::NONE);
        row.place(self.downgrade(), place);
        if self.0.slim {
            row.slim();
        } else if !self.0.plain {
            row.dress();
        }
    }

    pub fn insert_before(&self, row: &Row, before: &Row) {
        self.put(row, before, 0);
    }

    pub fn insert_after(&self, row: &Row, after: &Row) {
        self.put(row, after, 1);
    }

    fn put(&self, row: &Row, near: &Row, offset: i32) {
        if !self.holds(near) {
            return;
        }
        self.settle(row, near.placed());
        self.0.list.insert(row, near.index() + offset);
        self.0.frame.with(|frame| frame.refresh());
    }

    pub fn remove(&self, row: &Row) {
        if !self.holds(row) {
            return;
        }
        let focus = row.root().and_then(|root| root.focus());
        if focus.is_some_and(|focus| focus == *row || focus.is_ancestor(row)) {
            self.0
                .frame
                .with(|frame| frame.step(row, 1) || frame.step(row, -1));
        }
        self.0.list.remove(row);
        row.place(WeakPage::default(), Place::default());
        self.0.frame.with(|frame| frame.refresh());
    }

    pub fn heading(&self, heading: impl Into<Heading>) {
        let (place, row) = heading.into().parts(self.0.slim);
        self.0.next.replace(place);
        if let Some(row) = row {
            row.head();
            self.add(&row);
        }
    }

    pub fn lines(&self, lined: bool) {
        self.0.next.borrow_mut().lines(lined);
        self.0.list.invalidate_headers();
    }

    pub fn marks(&self, marked: bool) {
        self.0.next.borrow_mut().marks(marked);
    }

    pub fn append(&self, widget: &impl IsA<gtk::Widget>) {
        self.0.extras.append(widget);
        self.0.frame.with(|frame| frame.refresh());
    }

    pub fn clear(&self) {
        self.wipe();
        self.0.frame.with(|frame| frame.refresh());
    }

    fn wipe(&self) {
        for row in self.rows() {
            row.release();
        }
        self.0.list.remove_all();
        while let Some(child) = self.0.extras.first_child() {
            self.0.extras.remove(&child);
        }
        self.0.next.take();
    }

    pub(super) fn end(&self) {
        self.wipe();
        self.0.later.take();
    }

    pub fn later(&self, words: &[&str], build: impl FnOnce(&Page) + 'static) {
        let words = words.join(" ").to_lowercase();
        self.0.later.replace(Some(Later {
            words,
            build: Box::new(build),
        }));
        self.0.frame.with(|frame| frame.layout());
    }

    pub(super) fn due(&self, query: &Query, shown: bool) -> bool {
        let later = self.0.later.borrow();
        let Some(later) = later.as_ref() else {
            return false;
        };
        if query.is_empty() {
            shown
        } else {
            query.finds(&[&later.words, &self.0.name])
        }
    }

    pub(super) fn found(&self, query: &Query) -> bool {
        let mut rows = self.rows().into_iter();
        rows.any(|row| row.get_visible() && row.matches(query, &self.0.name))
    }

    pub(super) fn named(&self, query: &Query) -> bool {
        !query.is_empty() && query.finds(&[&self.0.name])
    }

    pub(super) fn build(&self) {
        let later = self.0.later.take();
        if let Some(later) = later {
            (later.build)(self);
        }
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        let children =
            std::iter::successors(self.0.list.first_child(), |child| child.next_sibling());
        children
            .filter_map(|child| child.downcast::<Row>().ok())
            .collect()
    }

    pub(super) fn holds(&self, row: &Row) -> bool {
        row.parent().as_ref() == Some(self.0.list.upcast_ref())
    }
}

impl WeakPage {
    pub fn upgrade(&self) -> Option<Page> {
        self.0.upgrade().map(Page)
    }
}
