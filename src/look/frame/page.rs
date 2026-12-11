use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use super::Weak;
use crate::look::row::Row;
use crate::look::{Weakly, caption};

#[derive(Clone)]
pub struct Page(pub(super) Rc<Sheet>);

pub(super) struct Sheet {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) help: String,
    pub(super) group: String,
    pub(super) entry: gtk::ListBoxRow,
    pub(super) section: gtk::Box,
    pub(super) title: gtk::Label,
    pub(super) list: gtk::ListBox,
    pub(super) extras: gtk::Box,
    next: RefCell<String>,
    frame: Weak,
}

impl Page {
    pub(super) fn new(
        frame: Weak,
        [id, label, help, group]: [&str; 4],
        query: Rc<RefCell<Vec<String>>>,
    ) -> Page {
        let entry = gtk::ListBoxRow::new();
        entry.set_child(Some(&caption(label, "page")));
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
        list.set_header_func(|row, _| {
            let heading = row
                .downcast_ref::<Row>()
                .map(Row::heading)
                .unwrap_or_default();
            if !heading.is_empty() && row.header().is_none() {
                row.set_header(Some(&caption(&heading, "heading")));
            }
        });
        let page_name = label.to_lowercase();
        list.set_filter_func(move |row| {
            let words = query.borrow();
            words.is_empty()
                || row
                    .downcast_ref::<Row>()
                    .is_none_or(|row| row.matches(&words, &page_name))
        });
        let extras = gtk::Box::new(gtk::Orientation::Vertical, 16);
        let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        section.append(&title);
        section.append(&list);
        section.append(&extras);
        Page(Rc::new(Sheet {
            id: id.to_string(),
            label: label.to_string(),
            help: help.to_string(),
            group: group.to_string(),
            entry,
            section,
            title,
            list,
            extras,
            next: RefCell::default(),
            frame,
        }))
    }

    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn add(&self, row: &Row) {
        row.set_heading(self.0.next.take());
        self.0.list.append(row);
        self.0.frame.with(|frame| frame.refresh());
    }

    pub fn remove(&self, row: &Row) {
        if !self.holds(row) {
            return;
        }
        let inside = row
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is_ancestor(row));
        if inside {
            self.0
                .frame
                .with(|frame| frame.step(row, 1) || frame.step(row, -1));
        }
        self.0.list.remove(row);
        self.0.frame.with(|frame| frame.refresh());
    }

    pub fn heading(&self, text: &str) {
        self.0.next.replace(text.to_string());
    }

    pub fn append(&self, widget: &impl IsA<gtk::Widget>) {
        self.0.extras.append(widget);
    }

    pub fn clear(&self) {
        self.0.list.remove_all();
        while let Some(child) = self.0.extras.first_child() {
            self.0.extras.remove(&child);
        }
        self.0.frame.with(|frame| frame.refresh());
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
