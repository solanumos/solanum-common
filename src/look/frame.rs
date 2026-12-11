mod page;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

pub use page::Page;

use super::caption;

#[derive(Clone)]
pub struct Frame {
    root: gtk::Box,
    inner: Rc<Inner>,
}

struct Inner {
    title: gtk::Label,
    help: gtk::Label,
    sections: gtk::Box,
    pages: RefCell<Vec<Page>>,
    current: RefCell<String>,
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(child));
    scroll
}

impl Default for Frame {
    fn default() -> Frame {
        Frame::new()
    }
}

impl Frame {
    pub fn new() -> Frame {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("frame");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("content");
        content.set_hexpand(true);
        let (title, help) = (caption("", "title"), caption("", "help"));
        let sections = gtk::Box::new(gtk::Orientation::Vertical, 24);
        sections.add_css_class("sections");
        for part in [
            title.upcast_ref(),
            help.upcast_ref(),
            scrolled(&sections).upcast_ref::<gtk::Widget>(),
        ] {
            content.append(part);
        }
        root.append(&content);
        Frame {
            root,
            inner: Rc::new(Inner {
                title,
                help,
                sections,
                pages: RefCell::default(),
                current: RefCell::default(),
            }),
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn page(&self, id: &str, label: &str, help: &str) -> Page {
        let inner = &self.inner;
        let page = Page::new([id, label, help]);
        inner.sections.append(&page.0.section);
        inner.pages.borrow_mut().push(page.clone());
        if inner.current.borrow().is_empty() {
            self.show(id);
        } else {
            self.layout();
        }
        page
    }

    fn find(&self, id: &str) -> Option<Page> {
        self.inner
            .pages
            .borrow()
            .iter()
            .find(|page| page.id() == id)
            .cloned()
    }

    pub fn show(&self, id: &str) {
        let inner = &self.inner;
        if self.find(id).is_none() {
            return;
        }
        inner.current.replace(id.to_string());
        self.layout();
    }

    pub fn current(&self) -> String {
        self.inner.current.borrow().clone()
    }

    fn layout(&self) {
        let inner = &self.inner;
        let current = self.current();
        let pages = inner.pages.borrow().clone();
        let page = pages.iter().find(|page| page.0.id == current);
        if let Some(page) = page {
            inner.title.set_text(&page.0.label);
            inner.help.set_text(&page.0.help);
        }
        inner
            .help
            .set_visible(page.is_some() && !inner.help.text().is_empty());
        self.refresh();
    }

    fn refresh(&self) {
        let inner = &self.inner;
        let current = self.current();
        for page in inner.pages.borrow().iter() {
            let shown = page.0.id == current;
            page.0.section.set_visible(shown);
        }
    }
}
