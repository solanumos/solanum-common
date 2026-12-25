mod heading;
mod hints;
mod keys;
mod page;
mod query;
mod sight;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak as Gone};

use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

pub use heading::Heading;
pub(super) use heading::Place;
pub use page::{Page, WeakPage};
pub(super) use query::Query;

use super::pane::Pane;
use super::room::{column, middle};
use super::row::Row;
use super::slide::Slide;
use super::{Heard, Hint, Hints, Weakly, caption};
use crate::words::t;

pub const SIDE: i32 = 256;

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
    plain: bool,
    slim: bool,
    topped: Cell<bool>,
    search: gtk::SearchEntry,
    sidebar: gtk::ListBox,
    side: gtk::Box,
    pane: Pane,
    sheet: Option<Slide>,
    pages_button: gtk::Button,
    page_name: gtk::Label,
    content: gtk::Box,
    room: gtk::ScrolledWindow,
    span: Cell<i32>,
    fitting: Cell<bool>,
    title: gtk::Label,
    help: gtk::Label,
    sections: gtk::Box,
    empty: gtk::Label,
    hints: Hints,
    pages: RefCell<Vec<Page>>,
    query: Rc<RefCell<Query>>,
    group: RefCell<String>,
    current: RefCell<String>,
    picked: RefCell<Option<Heard>>,
    searched: RefCell<Option<Heard>>,
    asked: RefCell<String>,
    told: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Vec<Hint>)>>,
    last: glib::WeakRef<Row>,
    fresh: Cell<bool>,
    goal: glib::WeakRef<Row>,
    watched: Cell<bool>,
    started: Cell<bool>,
    stepping: Cell<bool>,
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_overlay_scrolling(false);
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
        Frame::build(false, false)
    }

    pub fn without_sidebar() -> Frame {
        Frame::build(true, false)
    }

    pub fn for_panel() -> Frame {
        Frame::build(true, true)
    }

    fn build(plain: bool, slim: bool) -> Frame {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("frame");
        root.add_css_class(if plain { "plain" } else { "paged" });
        let search = crate::look::search();
        search.set_width_chars(8);
        search.set_max_width_chars(8);
        search.set_key_capture_widget(Some(&root));
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("pages");
        sidebar.update_property(&[gtk::accessible::Property::Label(&t("Pages", &[]))]);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("content");
        content.set_hexpand(true);
        let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side.add_css_class("sidebar");
        side.set_size_request(SIDE, -1);
        let pane = Pane::new(&sidebar);
        let page_name = gtk::Label::new(None);
        let chosen = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        chosen.append(&page_name);
        chosen.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let pages_button = gtk::Button::builder()
            .child(&chosen)
            .halign(gtk::Align::Start)
            .visible(false)
            .build();
        pages_button.add_css_class("name");
        pages_button.add_css_class("current");
        pages_button.update_property(&[gtk::accessible::Property::Label(&t("Pages", &[]))]);
        if plain {
            search.set_visible(false);
            content.append(&search);
        } else {
            side.append(&search);
            side.append(&pages_button);
            side.append(pane.widget());
            root.append(&side);
        }
        let (title, help, empty) = (
            caption("", "title"),
            caption("", "help"),
            caption("", "help"),
        );
        let sections = gtk::Box::new(gtk::Orientation::Vertical, if plain { 24 } else { 20 });
        sections.add_css_class("sections");
        sections.append(&empty);
        let hints = Hints::new();
        hints.widget().set_visible(!plain);
        let sheet = (!plain).then(|| Slide::new(&middle(&sections, "column")));
        if let Some(sheet) = &sheet {
            let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
            words.append(&title);
            words.append(&help);
            hints.centre();
            content.append(&middle(&words, "top"));
            content.append(sheet.widget());
        } else {
            content.append(&title);
            content.append(&help);
            content.append(&scrolled(&sections));
        }
        content.append(hints.widget());
        let room = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .hexpand(true)
            .vexpand(true)
            .child(&content)
            .build();
        root.append(&room);
        let frame = Frame {
            root,
            inner: Rc::new(Inner {
                plain,
                slim,
                topped: Cell::new(false),
                search,
                sidebar,
                side,
                pane,
                sheet,
                pages_button,
                page_name,
                content,
                room,
                span: Cell::new(0),
                fitting: Cell::new(false),
                title,
                help,
                sections,
                empty,
                hints,
                pages: RefCell::default(),
                query: Rc::default(),
                group: RefCell::default(),
                current: RefCell::default(),
                picked: RefCell::default(),
                searched: RefCell::default(),
                asked: RefCell::default(),
                told: RefCell::default(),
                last: glib::WeakRef::new(),
                fresh: Cell::new(false),
                goal: glib::WeakRef::new(),
                watched: Cell::new(false),
                started: Cell::new(false),
                stepping: Cell::new(false),
            }),
        };
        frame.wire();
        frame.keys();
        frame
    }

    fn weak(&self) -> Weak {
        Weak(self.root.downgrade(), Rc::downgrade(&self.inner))
    }

    fn wire(&self) {
        let kept = self.inner.clone();
        self.root.connect_destroy(move |_| kept.end());
        let inner = &self.inner;
        if let Some(sheet) = &inner.sheet {
            let frame = self.weak();
            sheet.stop_at(move |_| frame.with(|frame| frame.stops()));
            sheet.keep();
            let port = sheet.view().child().and_downcast::<gtk::Viewport>();
            port.iter().for_each(|port| port.set_scroll_to_focus(false));
        }
        for view in [&inner.room, inner.pane.view()] {
            let frame = self.weak();
            view.hadjustment()
                .connect_changed(move |_| frame.with(|frame| frame.refit()));
        }
        if !inner.plain {
            let frame = self.weak();
            let settings = self.root.settings();
            settings.connect_gtk_xft_dpi_notify(move |_| frame.with(|frame| frame.refit()));
        }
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
        let frame = self.weak();
        inner
            .search
            .connect_search_changed(move |_| frame.with(|frame| frame.layout()));
        let frame = self.weak();
        inner.pages_button.connect_clicked(move |_| {
            frame.with(|frame| {
                let listed = frame.listed();
                frame.list_pages(!listed);
            });
        });
        let frame = self.weak();
        inner.search.connect_changed(move |search| {
            let typed = !search.text().is_empty();
            frame.with(|frame| {
                if frame.inner.plain {
                    if !typed && search.focus_child().is_some() {
                        frame.enter_rows();
                    }
                    search.set_visible(typed);
                }
                if typed {
                    frame.seek();
                }
            });
        });
    }

    fn seek(&self) {
        let search = &self.inner.search;
        let focus = self.focused();
        if !focus.is_some_and(|focus| focus.is_ancestor(search)) {
            search.grab_focus();
            search.set_position(-1);
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    fn focused(&self) -> Option<gtk::Widget> {
        self.root.root().and_then(|root| root.focus())
    }

    pub fn group(&self, label: &str) {
        self.inner.group.replace(label.to_string());
    }

    pub fn page(&self, id: &str, label: &str, help: &str) -> Page {
        let inner = &self.inner;
        let group = inner.group.borrow().clone();
        let query = inner.query.clone();
        let form = [inner.plain, inner.slim];
        let page = Page::new(self.weak(), [id, label, help, &group], query, form);
        let frame = self.weak();
        page.0.list.connect_move_cursor(move |_, _, _, _, _| {
            frame.with(|frame| frame.stepped());
        });
        inner.sections.append(&page.0.section);
        inner.pages.borrow_mut().push(page.clone());
        inner.sidebar.append(&page.0.entry);
        if inner.current.borrow().is_empty() {
            self.show(id);
        } else {
            self.layout();
        }
        page
    }

    pub fn top(&self) -> Page {
        let inner = &self.inner;
        inner.topped.set(true);
        let page = self.page("top", "", "");
        let section = &page.0.section;
        inner.sections.remove(section);
        inner.content.insert_child_after(section, Some(&inner.help));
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
        if !inner.search.text().is_empty() {
            inner.search.set_text("");
        }
        if inner.sidebar.selected_row().as_ref() != Some(&page.0.entry) {
            inner.sidebar.select_row(Some(&page.0.entry));
        }
        self.layout();
        if changed {
            super::spent();
            inner.sheet.iter().for_each(|sheet| sheet.to(0.0));
        }
        inner.pane.follow();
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

    pub fn on_search(&self, searched: impl Fn(&str) + 'static) {
        self.inner.searched.replace(Some(Rc::new(searched)));
    }

    pub fn search(&self, text: &str) {
        self.inner.search.set_text(text);
        self.layout();
    }

    pub fn go(&self, row: &Row) {
        let inner = &self.inner;
        let page = inner
            .pages
            .borrow()
            .iter()
            .find(|page| page.holds(row))
            .cloned();
        let Some(page) = page else {
            return;
        };
        let turned = self.current() != page.id() || !inner.search.text().is_empty();
        if inner.plain {
            self.search("");
        } else {
            self.show(page.id());
        }
        self.list_pages(false);
        inner.goal.set(Some(row));
        if inner.started.get() {
            self.reach(turned);
        }
    }

    fn reach(&self, turned: bool) -> bool {
        let goal = self.inner.goal.upgrade();
        self.inner.goal.set(None);
        goal.is_some_and(|row| {
            let there = row.grab_focus();
            if !turned || !there {
                self.see(&row);
            }
            there
        })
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
        let query = inner.search.text().trim().to_lowercase();
        if inner.asked.replace(query.clone()) != query {
            inner.sheet.iter().for_each(|sheet| sheet.to(0.0));
            inner.fresh.set(!query.is_empty());
            let searched = inner.searched.borrow().clone();
            if let Some(searched) = searched {
                searched(&query);
            }
        }
        let current = self.current();
        let pages = inner.pages.borrow().clone();
        for loose in [false, true] {
            let asked = Query::new(&query, loose);
            for page in &pages {
                if page.due(&asked, inner.plain || page.0.id == current) {
                    page.build();
                }
            }
            let done = asked.is_empty() || pages.iter().any(|page| page.found(&asked));
            inner.query.replace(asked);
            if done {
                break;
            }
        }
        for page in &pages {
            page.0.list.invalidate_filter();
        }
        self.order();
        let searching = !query.is_empty();
        if searching {
            self.root.add_css_class("searching");
        } else {
            self.root.remove_css_class("searching");
        }
        let page = pages.iter().find(|page| page.0.id == current && !searching);
        if searching {
            inner.title.set_text(&t("Search", &[]));
            inner.sidebar.unselect_all();
            self.list_pages(false);
        }
        if let Some(page) = page {
            inner.title.set_text(&page.0.label);
            inner.help.set_text(&page.0.help);
            inner.page_name.set_text(&page.0.label);
            let name = gtk::accessible::Property::Description(&page.0.label);
            inner.pages_button.update_property(&[name]);
            if inner.sidebar.selected_row().as_ref() != Some(&page.0.entry) {
                inner.sidebar.select_row(Some(&page.0.entry));
            }
        }
        inner.title.set_visible(!inner.plain);
        self.refresh();
        inner
            .help
            .set_visible(!inner.plain && !inner.help.text().is_empty());
        self.retell();
    }

    fn ranked(&self) -> Vec<Page> {
        let mut pages = self.inner.pages.borrow().clone();
        let query = self.inner.query.borrow();
        let sections = self.inner.sections.upcast_ref::<gtk::Widget>();
        pages.sort_by_key(|page| {
            let below = page.0.section.parent().as_ref() == Some(sections);
            (below, !page.named(&query))
        });
        pages
    }

    fn order(&self) {
        let sections = &self.inner.sections;
        let mut before: gtk::Widget = self.inner.empty.clone().upcast();
        for page in self.ranked() {
            let section = page.0.section.clone().upcast::<gtk::Widget>();
            if section.parent().as_ref() != Some(sections.upcast_ref()) {
                continue;
            }
            if section.prev_sibling().as_ref() != Some(&before) {
                sections.reorder_child_after(&section, Some(&before));
            }
            before = section;
        }
    }

    fn refresh(&self) {
        let inner = &self.inner;
        let searching = !inner.query.borrow().is_empty();
        let current = self.current();
        let focus = self.focused();
        let (mut found, mut lost) = (0, false);
        for page in inner.pages.borrow().iter() {
            let rows = page.rows();
            let many = rows
                .iter()
                .filter(|row| row.get_visible() && row.is_child_visible())
                .count();
            let shown = if searching {
                many > 0
            } else {
                inner.plain || page.0.id == current
            };
            let titled = inner.plain && !inner.topped.get() && !page.0.label.is_empty();
            page.0.title.set_visible(titled);
            let filled = page.0.extras.first_child().is_some();
            page.0.extras.set_visible(filled && !searching);
            page.0.section.set_visible(shown);
            lost |= !shown
                && focus
                    .as_ref()
                    .is_some_and(|focus| focus.is_ancestor(&page.0.section));
            found += many;
        }
        if searching {
            let query = inner.asked.borrow();
            let words = match found {
                0 => t(
                    "Nothing matches %s. Press Esc to clear the search",
                    &[&query],
                ),
                1 => t("1 result for %s", &[&query]),
                _ => t("%d results for %s", &[&found, &query]),
            };
            inner.help.set_text(&words);
            inner.empty.set_text(&words);
        }
        inner
            .empty
            .set_visible(inner.plain && searching && found == 0);
        if lost {
            self.enter_rows();
        }
    }
}

impl Frame {
    fn refit(&self) {
        if self.inner.plain || self.inner.fitting.replace(true) {
            return;
        }
        let frame = self.weak();
        glib::idle_add_local_once(move || frame.with(|frame| frame.fit()));
    }

    fn tighten(&self) -> bool {
        let area = self.inner.room.width();
        let tight = area > 0 && area < column(&self.root);
        if tight == self.root.has_css_class("tight") {
            return false;
        }
        if tight {
            self.root.add_css_class("tight");
        } else {
            self.root.remove_css_class("tight");
        }
        true
    }

    fn fit(&self) {
        let inner = &self.inner;
        inner.fitting.set(false);
        if self.tighten() {
            self.refit();
            return;
        }
        let room = inner.room.hadjustment();
        let narrow = self.root.orientation() == gtk::Orientation::Vertical;
        let least = inner.content.measure(gtk::Orientation::Horizontal, -1).0;
        let wanted = if narrow {
            self.root.width() < inner.span.get() + least
        } else {
            room.upper() > room.page_size() + 0.5
        };
        if wanted == narrow {
            return;
        }
        if wanted {
            let paging = |focus: gtk::Widget| focus.is_ancestor(&inner.sidebar);
            if self.focused().is_some_and(paging) {
                self.enter_rows();
            }
            inner.span.set(inner.side.width());
            self.root.set_orientation(gtk::Orientation::Vertical);
            self.root.add_css_class("narrow");
        } else {
            self.root.set_orientation(gtk::Orientation::Horizontal);
            self.root.remove_css_class("narrow");
        }
        inner.pages_button.set_visible(wanted);
        inner.pane.widget().set_visible(!wanted);
        inner.room.set_visible(true);
        inner.pane.middle();
    }

    fn narrow(&self) -> bool {
        self.inner.pages_button.get_visible()
    }

    fn listed(&self) -> bool {
        self.narrow() && self.inner.pane.widget().get_visible()
    }

    fn list_pages(&self, listed: bool) {
        if !self.narrow() || self.listed() == listed {
            return;
        }
        let inner = &self.inner;
        inner.pane.widget().set_visible(listed);
        inner.room.set_visible(!listed);
        if listed {
            self.to_sidebar();
            inner.pane.middle();
        } else {
            self.enter_rows();
        }
    }
}

impl Inner {
    fn end(&self) {
        for page in self.pages.take() {
            page.end();
        }
        self.picked.take();
        self.searched.take();
    }
}
