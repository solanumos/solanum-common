mod page;

use std::cell::RefCell;
use std::rc::{Rc, Weak as Gone};

use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

pub use page::Page;

use super::{Heard, Weakly, caption};
use crate::words::t;

#[derive(Clone)]
pub struct Frame {
    root: gtk::Box,
    inner: Rc<Inner>,
}

#[derive(Clone)]
struct Weak(glib::WeakRef<gtk::Box>, Gone<Inner>);

impl Weakly<Frame> for Weak {
    fn with<R: Default>(&self, act: impl FnOnce(Frame) -> R) -> R {
        match (self.0.upgrade(), self.1.upgrade()) {
            (Some(root), Some(inner)) => act(Frame { root, inner }),
            _ => R::default(),
        }
    }
}

struct Inner {
    sidebar: gtk::ListBox,
    title: gtk::Label,
    help: gtk::Label,
    sections: gtk::Box,
    pages: RefCell<Vec<Page>>,
    group: RefCell<String>,
    current: RefCell<String>,
    picked: RefCell<Option<Heard>>,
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
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("pages");
        sidebar.update_property(&[gtk::accessible::Property::Label(&t("Pages", &[]))]);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("content");
        content.set_hexpand(true);
        let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side.add_css_class("sidebar");
        side.append(&scrolled(&sidebar));
        root.append(&side);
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
        let frame = Frame {
            root,
            inner: Rc::new(Inner {
                sidebar,
                title,
                help,
                sections,
                pages: RefCell::default(),
                group: RefCell::default(),
                current: RefCell::default(),
                picked: RefCell::default(),
            }),
        };
        frame.wire();
        frame
    }

    fn weak(&self) -> Weak {
        Weak(self.root.downgrade(), Rc::downgrade(&self.inner))
    }

    fn wire(&self) {
        let kept = self.inner.clone();
        self.root
            .connect_destroy(move |_| kept.pages.borrow_mut().clear());
        let inner = &self.inner;
        let frame = self.weak();
        inner.sidebar.connect_row_selected(move |_, entry| {
            if let Some(entry) = entry {
                frame.with(|frame| frame.picked(entry.index()));
            }
        });
        let frame = self.weak();
        inner.sidebar.set_header_func(move |entry, before| {
            frame.with(|frame| frame.head(entry, before));
        });
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn group(&self, label: &str) {
        self.inner.group.replace(label.to_string());
    }

    pub fn page(&self, id: &str, label: &str, help: &str) -> Page {
        let inner = &self.inner;
        let group = inner.group.borrow().clone();
        let page = Page::new([id, label, help, &group]);
        inner.sections.append(&page.0.section);
        inner.sidebar.append(&page.0.entry);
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
        let Some(page) = self.find(id) else {
            return;
        };
        let changed = inner.current.replace(id.to_string()) != id;
        if inner.sidebar.selected_row().as_ref() != Some(&page.0.entry) {
            inner.sidebar.select_row(Some(&page.0.entry));
        }
        self.layout();
        let picked = inner.picked.borrow().clone();
        if let (true, Some(picked)) = (changed, picked) {
            picked(id);
        }
    }

    pub fn current(&self) -> String {
        self.inner.current.borrow().clone()
    }

    pub fn on_page(&self, picked: impl Fn(&str) + 'static) {
        self.inner.picked.replace(Some(Rc::new(picked)));
    }

    fn head(&self, entry: &gtk::ListBoxRow, before: Option<&gtk::ListBoxRow>) {
        let pages = self.inner.pages.borrow();
        let group = |row: &gtk::ListBoxRow| {
            let at = usize::try_from(row.index()).ok();
            at.and_then(|at| pages.get(at))
                .map(|page| page.0.group.clone())
        };
        let mine = group(entry).unwrap_or_default();
        let shown = !mine.is_empty() && before.and_then(group).as_ref() != Some(&mine);
        entry.set_header(shown.then(|| caption(&mine, "heading")).as_ref());
    }

    fn picked(&self, index: i32) {
        let at = usize::try_from(index).ok();
        let id = at.and_then(|at| {
            self.inner
                .pages
                .borrow()
                .get(at)
                .map(|page| page.id().to_string())
        });
        if let Some(id) = id {
            self.show(&id);
        }
    }

    fn layout(&self) {
        let inner = &self.inner;
        let current = self.current();
        let pages = inner.pages.borrow().clone();
        let page = pages.iter().find(|page| page.0.id == current);
        if let Some(page) = page {
            inner.title.set_text(&page.0.label);
            inner.help.set_text(&page.0.help);
            if inner.sidebar.selected_row().as_ref() != Some(&page.0.entry) {
                inner.sidebar.select_row(Some(&page.0.entry));
            }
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
