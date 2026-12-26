use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Frame, Page};
use crate::look::held::typing;
use crate::look::row::Row;
use crate::look::{Leap, Weakly, down, enters, leap, press};

impl Frame {
    pub(super) fn keys(&self) {
        let inner = &self.inner;
        let frame = self.weak();
        inner.sidebar.connect_row_activated(move |_, _| {
            frame.with(|frame| frame.enter_rows());
        });
        let frame = self.weak();
        inner.search.connect_activate(move |_| {
            frame.with(|frame| frame.enter_rows());
        });
        let frame = self.weak();
        inner
            .search
            .connect_stop_search(move |_| frame.with(|frame| frame.leave()));
        let down = gtk::EventControllerKey::new();
        down.set_propagation_phase(gtk::PropagationPhase::Capture);
        let frame = self.weak();
        down.connect_key_pressed(move |_, key, _, _| {
            glib::Propagation::from(
                key == gdk::Key::Down
                    && frame
                        .with(|frame| frame.enter_rows() || !frame.inner.search.text().is_empty()),
            )
        });
        inner.search.add_controller(down);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let frame = self.weak();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            glib::Propagation::from(frame.with(|frame| frame.shortcut(key, modifiers)))
        });
        self.root.add_controller(keys);
        let escape = gtk::EventControllerKey::new();
        let frame = self.weak();
        escape.connect_key_pressed(move |_, key, _, _| {
            let leaving = key == gdk::Key::Escape;
            if leaving {
                frame.with(|frame| frame.leave());
            }
            glib::Propagation::from(leaving)
        });
        self.root.add_controller(escape);
        let frame = self.weak();
        self.root.connect_map(move |_| {
            frame.with(|frame| frame.watch());
            crate::look::spent();
        });
    }

    fn shortcut(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let focus = self.focused();
        let Some(focus) =
            focus.filter(|focus| focus.ancestor(gtk::Popover::static_type()).is_none())
        else {
            return false;
        };
        if let Some(row) = focus.downcast_ref::<Row>() {
            if row.pressed(key, modifiers) {
                return true;
            }
            if let Some(direction) = down(key) {
                if !self.step(row, direction) && self.inner.slim {
                    self.slide(direction);
                }
                return true;
            }
            if let Some(leap) = leap(key).filter(|_| self.inner.sheet.is_some()) {
                self.leap(row, leap);
                return true;
            }
        }
        if let Some(leap) = leap(key).filter(|_| focus.is_ancestor(&self.inner.sidebar)) {
            return self.inner.pane.leap(leap);
        }
        let typing = typing(Some(&focus));
        match key {
            gdk::Key::slash if !typing => {
                self.inner.search.set_visible(true);
                self.inner.search.grab_focus()
            }
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab if !focus.is::<gtk::TextView>() => {
                self.tab(
                    key == gdk::Key::ISO_Left_Tab
                        || modifiers.contains(gdk::ModifierType::SHIFT_MASK),
                );
                true
            }
            key if !typing && enters(key) => press(&focus),
            _ => false,
        }
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        let rows = self.shown().into_iter();
        rows.filter(|row| row.is_sensitive() && row.is_focusable())
            .collect()
    }

    pub(super) fn step(&self, row: &Row, direction: i32) -> bool {
        let rows = self.rows();
        let at = rows.iter().position(|each| each == row);
        let next = at.and_then(|at| at.checked_add_signed(direction as isize));
        self.stepped();
        let moved = next
            .and_then(|next| rows.get(next))
            .is_some_and(|next| next.grab_focus());
        if !moved {
            self.see(row);
        }
        moved
    }

    fn leap(&self, row: &Row, leap: Leap) {
        let sheet = self.inner.sheet.as_ref();
        let next = sheet.and_then(|sheet| sheet.beyond(row, self.rows(), leap));
        self.stepped();
        if !next.is_some_and(|next| next.grab_focus()) {
            self.see(row);
        }
    }

    fn slide(&self, direction: i32) {
        let view = gtk::ScrolledWindow::static_type();
        let view = self.inner.sections.ancestor(view);
        if let Some(view) = view.and_downcast::<gtk::ScrolledWindow>() {
            let along = view.vadjustment();
            along.set_value(along.value() + f64::from(direction) * along.step_increment());
        }
    }

    pub(super) fn enter_rows(&self) -> bool {
        if self.listed() {
            self.list_pages(false);
            return true;
        }
        let typed = self.inner.search.text().trim().to_lowercase();
        if *self.inner.asked.borrow() != typed {
            self.layout();
        }
        let last = self.inner.last.upgrade();
        let last = last.filter(|_| !self.inner.fresh.get());
        let rows = self.rows();
        match last.filter(|row| rows.contains(row)) {
            Some(row) => row.grab_focus(),
            None => rows
                .iter()
                .find(|row| row.is_activatable())
                .or(rows.first())
                .is_some_and(|row| row.grab_focus()),
        }
    }

    fn nearest(&self, row: &Row) -> Option<Row> {
        let rows = self.rows();
        let walk = |next: fn(&gtk::Widget) -> Option<gtk::Widget>| {
            std::iter::successors(next(row.upcast_ref()), next)
                .filter_map(|each| each.downcast::<Row>().ok())
                .find(|each| rows.contains(each))
        };
        walk(|each| each.next_sibling()).or_else(|| walk(|each| each.prev_sibling()))
    }

    fn adrift(&self) -> bool {
        self.focused().is_none_or(|focus| {
            let holds = focus.is::<gtk::ListBox>() || focus.is::<gtk::ScrolledWindow>();
            holds && focus.is_ancestor(&self.root)
        })
    }

    fn recover(&self) {
        let there = self.root.is_mapped() && self.inner.started.get();
        if !there || !self.adrift() {
            return;
        }
        let frame = self.weak();
        glib::idle_add_local_once(move || {
            frame.with(|frame| {
                if !frame.adrift() {
                    return;
                }
                let last = frame.inner.last.upgrade();
                let gone = last.filter(|row| !frame.rows().contains(row));
                let near = gone.and_then(|row| frame.nearest(&row));
                if near.is_none_or(|row| !row.grab_focus()) && !frame.enter_rows() {
                    frame.retell();
                }
            });
        });
    }

    pub(super) fn extras(&self) -> Option<gtk::Box> {
        let focus = self.focused();
        let within = |page: &&Page| {
            let section = &page.0.section;
            focus
                .as_ref()
                .is_some_and(|focus| focus.is_ancestor(section))
        };
        let page = self.inner.pages.borrow().iter().find(within).cloned();
        let page = page.or_else(|| self.find(&self.current()));
        page.map(|page| page.0.extras.clone())
            .filter(|extras| extras.is_mapped())
    }

    fn tab(&self, back: bool) {
        let inner = &self.inner;
        let focus = self.focused();
        let within = |widget: &gtk::Widget| {
            focus
                .as_ref()
                .is_some_and(|focus| focus.is_ancestor(widget))
        };
        let extras = self.extras();
        let direction = if back {
            gtk::DirectionType::TabBackward
        } else {
            gtk::DirectionType::TabForward
        };
        let zone = match &extras {
            _ if within(inner.sidebar.upcast_ref()) => 2,
            _ if within(inner.search.upcast_ref()) => 2 * usize::from(!back),
            Some(extras) if within(extras.upcast_ref()) => {
                if extras.child_focus(direction) {
                    return;
                }
                1
            }
            _ => 0,
        };
        let seeking = within(inner.search.upcast_ref());
        for step in 1..=if seeking { 3 } else { 2 } {
            let next = if back {
                (zone + 3 - step) % 3
            } else {
                (zone + step) % 3
            };
            let moved = match next {
                0 => self.enter_rows(),
                1 => extras
                    .as_ref()
                    .is_some_and(|extras| extras.child_focus(direction)),
                _ => !inner.plain && self.to_sidebar(),
            };
            if moved {
                return;
            }
        }
        if !inner.query.borrow().is_empty() {
            inner.search.grab_focus();
        }
    }

    pub(super) fn to_sidebar(&self) -> bool {
        self.list_pages(true);
        let sidebar = &self.inner.sidebar;
        let entry = sidebar.selected_row().or_else(|| sidebar.row_at_index(0));
        sidebar.is_mapped() && entry.is_some_and(|entry| entry.grab_focus())
    }

    fn leave(&self) {
        let inner = &self.inner;
        if self.listed() {
            self.list_pages(false);
            return;
        }
        let focus = self.focused();
        if typing(focus.as_ref()) && !focus.is_some_and(|focus| focus.is_ancestor(&inner.search)) {
            self.enter_rows();
            return;
        }
        if !inner.search.text().is_empty() {
            inner.search.set_text("");
            self.layout();
            self.enter_rows();
            return;
        }
        if let Some(window) = self.root.root().and_downcast::<gtk::Window>() {
            window.close();
        }
    }

    fn watch(&self) {
        let inner = &self.inner;
        if inner.watched.replace(true) {
            return;
        }
        if let Some(window) = self.root.root().and_downcast::<gtk::Window>() {
            let frame = self.weak();
            window.connect_focus_widget_notify(move |_| {
                frame.with(|frame| {
                    frame.retell();
                    frame.recover();
                    frame.follow();
                });
            });
            let frame = self.weak();
            window.connect_unrealize(move |window| {
                if !gtk::Window::list_toplevels().contains(window.upcast_ref()) {
                    frame.with(|frame| frame.inner.end());
                }
            });
        }
        let frame = self.weak();
        glib::idle_add_local_once(move || {
            frame.with(|frame| {
                frame.inner.started.set(true);
                let last = frame.inner.last.upgrade();
                if last.is_some_and(|row| !row.is_activatable()) {
                    frame.inner.last.set(None);
                }
                if !frame.reach(true) {
                    frame.enter_rows();
                }
                frame.inner.pane.middle();
                frame.retell();
            });
        });
    }
}
