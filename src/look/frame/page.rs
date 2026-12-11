use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::look::caption;
use crate::look::row::Row;

#[derive(Clone)]
pub struct Page(pub(super) Rc<Sheet>);

pub(super) struct Sheet {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) help: String,
    pub(super) group: String,
    pub(super) entry: gtk::ListBoxRow,
    pub(super) section: gtk::Box,
    pub(super) list: gtk::ListBox,
}

impl Page {
    pub(super) fn new([id, label, help, group]: [&str; 4]) -> Page {
        let entry = gtk::ListBoxRow::new();
        entry.set_child(Some(&caption(label, "page")));
        entry.update_property(&[gtk::accessible::Property::Label(label)]);
        let list = gtk::ListBox::new();
        list.add_css_class("rows");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.update_property(&[gtk::accessible::Property::Label(label)]);
        let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        section.append(&list);
        Page(Rc::new(Sheet {
            id: id.to_string(),
            label: label.to_string(),
            help: help.to_string(),
            group: group.to_string(),
            entry,
            section,
            list,
        }))
    }

    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn add(&self, row: &Row) {
        self.0.list.append(row);
    }
}
