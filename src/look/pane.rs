use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

use super::slide::{Slide, Span, Stops, WeakSlide};

const NEAR: f64 = 8.0;
const LAID: u32 = 2;

#[derive(Clone)]
pub struct Pane {
    slide: Slide,
    list: gtk::ListBox,
    stepping: Rc<Cell<bool>>,
}

struct Weak {
    slide: WeakSlide,
    list: glib::WeakRef<gtk::ListBox>,
    stepping: Rc<Cell<bool>>,
}

impl Weak {
    fn upgrade(&self) -> Option<Pane> {
        Some(Pane {
            slide: self.slide.upgrade()?,
            list: self.list.upgrade()?,
            stepping: self.stepping.clone(),
        })
    }
}

impl Pane {
    pub fn new(list: &gtk::ListBox) -> Pane {
        let pane = Pane {
            slide: Slide::new(list, true),
            list: list.clone(),
            stepping: Rc::default(),
        };
        let weak = pane.downgrade();
        pane.slide.stop_at(move || {
            let pane = weak.upgrade();
            pane.map_or_else(Stops::default, |pane| pane.stops())
        });
        let stepping = pane.stepping.clone();
        list.connect_move_cursor(move |_, _, _, _, _| stepping.set(true));
        pane
    }

    fn downgrade(&self) -> Weak {
        Weak {
            slide: self.slide.downgrade(),
            list: self.list.downgrade(),
            stepping: self.stepping.clone(),
        }
    }

    fn stops(&self) -> Stops {
        let (slide, list) = (&self.slide, &self.list);
        let mut at = vec![0.0];
        for row in (0..).map_while(|index| list.row_at_index(index)) {
            let own = slide.span(&row).filter(|(top, _)| *top > NEAR);
            let group = row.header().and_then(|header| slide.span(&header));
            at.extend(group.map(|(top, _)| top + NEAR));
            at.extend(own.map(|(top, _)| top));
        }
        at.sort_by(f64::total_cmp);
        let held = list.selected_row().and_then(|row| slide.span(&row));
        Stops { at, held }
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
