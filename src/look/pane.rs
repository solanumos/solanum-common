use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

use super::slide::{Slide, Span, Stops, WeakSlide};
use super::{Leap, Weakly, caption};
use crate::words::t;

const NEAR: f64 = 8.0;
const LAID: u32 = 2;
const HAIR: f64 = 0.5;

#[derive(Clone)]
pub struct Pane {
    slide: Slide,
    list: gtk::ListBox,
    stepping: Rc<Cell<bool>>,
    foot: Foot,
}

struct Weak {
    slide: WeakSlide,
    list: glib::WeakRef<gtk::ListBox>,
    stepping: Rc<Cell<bool>>,
    foot: Foot,
}

#[derive(Clone)]
struct Foot {
    root: gtk::Box,
    cover: gtk::Box,
    strip: gtk::Box,
    word: gtk::Label,
    next: Rc<Cell<f64>>,
    waiting: Rc<Cell<bool>>,
}

impl Foot {
    fn new() -> Foot {
        let [root, cover] = [(); 2].map(|()| gtk::Box::new(gtk::Orientation::Vertical, 0));
        root.add_css_class("below");
        root.set_valign(gtk::Align::End);
        root.set_visible(false);
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        strip.add_css_class("strip");
        let word = caption("", "heading");
        word.set_wrap(false);
        strip.append(&word);
        strip.append(&caption(" ", "hint"));
        root.append(&cover);
        root.append(&strip);
        Foot {
            root,
            cover,
            strip,
            word,
            next: Rc::default(),
            waiting: Rc::default(),
        }
    }
}

impl Weak {
    fn stirred(self: &Rc<Self>) {
        if self.foot.waiting.replace(true) {
            return;
        }
        let own = self.clone();
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            own.foot.waiting.set(false);
            if let Some(pane) = own.upgrade() {
                pane.count();
            }
            glib::ControlFlow::Break
        });
    }

    fn upgrade(&self) -> Option<Pane> {
        Some(Pane {
            slide: self.slide.upgrade()?,
            list: self.list.upgrade()?,
            stepping: self.stepping.clone(),
            foot: self.foot.clone(),
        })
    }
}

fn stops(slide: &Slide, list: &gtk::ListBox) -> Stops {
    let mut at = Vec::new();
    for row in (0..).map_while(|index| list.row_at_index(index)) {
        let own = slide.span(&row).filter(|(top, _)| *top > NEAR);
        let group = row.header().and_then(|header| slide.span(&header));
        at.extend(group.map(|(top, _)| top + NEAR));
        at.extend(own.map(|(top, _)| top));
    }
    let held = list.selected_row().and_then(|row| slide.span(&row));
    Stops { at, held }
}

impl Pane {
    pub fn new(list: &gtk::ListBox) -> Pane {
        let pane = Pane {
            slide: Slide::quiet(list),
            list: list.clone(),
            stepping: Rc::default(),
            foot: Foot::new(),
        };
        pane.stand();
        let weak = list.downgrade();
        pane.slide
            .stop_at(move |slide| weak.with(|list| stops(slide, &list)));
        let stepping = pane.stepping.clone();
        list.connect_move_cursor(move |_, _, _, _, _| stepping.set(true));
        pane
    }

    fn stand(&self) {
        self.widget().add_overlay(&self.foot.root);
        let along = self.view().vadjustment();
        let weak = Rc::new(self.downgrade());
        let own = weak.clone();
        along.connect_value_changed(move |_| own.stirred());
        along.connect_changed(move |_| weak.stirred());
        let click = gtk::GestureClick::new();
        let (slide, next) = (self.slide.downgrade(), self.foot.next.clone());
        click.connect_released(move |_, _, _, _| {
            if let Some(slide) = slide.upgrade() {
                slide.to(next.get());
            }
        });
        self.foot.root.add_controller(click);
        self.slide.wheel(&self.foot.root, true);
    }

    fn count(&self) {
        let (foot, view) = (&self.foot, self.view());
        let whole = f64::from(self.widget().height());
        let rows = (0..).map_while(|at| self.list.row_at_index(at));
        let spans: Vec<Span> = rows
            .filter_map(|row| {
                let (top, end) = self.slide.span(&row)?;
                let group = row.header().and_then(|header| self.slide.span(&header));
                Some((group.map_or(top, |(top, _)| top), end))
            })
            .collect();
        let Some((_, end)) = spans.last().copied().filter(|_| whole > HAIR) else {
            return;
        };
        let strip = foot.strip.measure(gtk::Orientation::Vertical, -1).1;
        let roomy = whole > f64::from(strip) * 2.0;
        self.slide.foot(if roomy { strip } else { 0 });
        let value = view.vadjustment().value();
        let more = roomy && end > value + whole + HAIR;
        view.set_margin_bottom(if more { strip } else { 0 });
        foot.root.set_visible(more);
        if !more {
            return;
        }
        let edge = value + whole - f64::from(strip);
        let hidden = spans.iter().filter(|(_, end)| *end > edge + HAIR);
        foot.word.set_text(&t("%d more below", &[&hidden.count()]));
        let first = spans.iter().find(|(_, end)| *end > edge + HAIR);
        let top = first.map_or(edge, |(top, _)| *top);
        let high = (edge - top).clamp(0.0, edge - value).ceil();
        foot.cover.set_size_request(-1, high as i32);
        foot.next.set(top);
    }

    fn downgrade(&self) -> Weak {
        Weak {
            slide: self.slide.downgrade(),
            list: self.list.downgrade(),
            stepping: self.stepping.clone(),
            foot: self.foot.clone(),
        }
    }

    pub fn widget(&self) -> &gtk::Overlay {
        self.slide.widget()
    }

    pub fn view(&self) -> &gtk::ScrolledWindow {
        self.slide.view()
    }

    pub fn middle(&self) {
        let (weak, frames) = (self.downgrade(), Cell::new(0));
        self.view().add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < LAID {
                return glib::ControlFlow::Continue;
            }
            if let Some(pane) = weak.upgrade() {
                let row = pane.list.selected_row();
                let own = row.and_then(|row| pane.slide.span(&row));
                own.into_iter().for_each(|own| pane.slide.centre(own));
            }
            glib::ControlFlow::Break
        });
    }

    pub(super) fn leap(&self, leap: Leap) -> bool {
        let all = (0..).map_while(|at| self.list.row_at_index(at));
        let all = all.filter(|row| row.is_child_visible() && row.is_focusable());
        let focus = || self.list.focus_child().and_downcast();
        let own = self.list.selected_row().or_else(focus);
        let next = own.and_then(|own| self.slide.beyond(&own, all.collect(), leap));
        if let Some(next) = &next {
            self.stepping.set(true);
            self.list.select_row(Some(next));
            next.grab_focus();
        }
        true
    }

    pub fn follow(&self) {
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(pane) = weak.upgrade() {
                pane.bring();
            }
        });
    }

    fn bring(&self) {
        let stepped = self.stepping.take();
        let row = self.list.selected_row();
        let Some((own, at)) = row.and_then(|row| Some((self.slide.span(&row)?, row.index())))
        else {
            return;
        };
        if !stepped && !self.slide.touches(own) {
            self.slide.centre(own);
            return;
        }
        let near = |way: i32| -> Option<Span> {
            let next = self.list.row_at_index(at + way).filter(|_| stepped)?;
            self.slide.span(&next)
        };
        let (before, after) = (near(-1).unwrap_or(own), near(1).unwrap_or(own));
        self.slide.see((before.0, after.1), own);
    }
}
