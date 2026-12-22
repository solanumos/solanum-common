use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{cairo, glib};
use gtk4 as gtk;

use crate::status::Status;
use crate::words::t;

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
const UNIT: i32 = 4;
const SIZE: i32 = 11;
const TICK: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Quarter,
    Half,
    Step(u8),
}

impl Tone {
    fn level(self) -> u8 {
        match self {
            Tone::Quarter => 4,
            Tone::Half => 8,
            Tone::Step(step) => step.min(16),
        }
    }
}

fn word(status: Status) -> String {
    match status {
        Status::Pass => t("Pass", &[]),
        Status::Fail => t("Fail", &[]),
        Status::Warn => t("Warn", &[]),
        Status::Running => String::from("..."),
        Status::NotRun => String::from("--"),
    }
}

fn class(status: Status) -> &'static str {
    match status {
        Status::Pass => "pass",
        Status::Fail => "fail",
        Status::Warn => "warn",
        Status::Running => "running",
        Status::NotRun => "waiting",
    }
}

pub(super) fn told(status: Status) -> String {
    match status {
        Status::Pass => t("Passed", &[]),
        Status::Fail => t("Failed", &[]),
        Status::Warn => t("Warning", &[]),
        Status::Running => t("Running", &[]),
        Status::NotRun => t("Not run", &[]),
    }
}

fn lit(status: Status, x: i32, y: i32, phase: i32) -> bool {
    let edge = x == 0 || y == 0 || x == SIZE - 1 || y == SIZE - 1;
    match status {
        Status::Pass => true,
        Status::Fail => edge || (x + y) % 3 == 0,
        Status::Warn => edge || (x + y) % 2 == 0,
        Status::Running => edge || (x + y + phase) % 2 == 0,
        Status::NotRun => edge,
    }
}

#[derive(Clone)]
pub struct Mark {
    root: gtk::Box,
    pattern: gtk::DrawingArea,
    word: gtk::Label,
    status: Rc<Cell<Status>>,
    phase: Rc<Cell<i32>>,
    ticking: Rc<Cell<bool>>,
}

fn paint(area: &gtk::DrawingArea, cr: &cairo::Context) {
    let colour = area.color();
    cr.set_source_rgba(
        colour.red().into(),
        colour.green().into(),
        colour.blue().into(),
        colour.alpha().into(),
    );
}

fn plain() -> gtk::DrawingArea {
    glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .build()
}

impl Mark {
    pub fn new(status: Status) -> Mark {
        let root: gtk::Box = glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Img)
            .property("spacing", 4)
            .build();
        root.add_css_class("mark");
        let pattern = plain();
        pattern.set_content_width(SIZE);
        pattern.set_content_height(SIZE);
        pattern.set_valign(gtk::Align::Center);
        let word = gtk::Label::new(None);
        word.add_css_class("word");
        word.set_width_chars(4);
        word.set_xalign(0.0);
        word.update_state(&[gtk::accessible::State::Hidden(true)]);
        root.append(&pattern);
        root.append(&word);
        let mark = Mark {
            root,
            pattern,
            word,
            status: Rc::new(Cell::new(status)),
            phase: Rc::default(),
            ticking: Rc::default(),
        };
        let (shown, phase) = (mark.status.clone(), mark.phase.clone());
        mark.pattern.set_draw_func(move |area, cr, _, _| {
            paint(area, cr);
            for y in 0..SIZE {
                for x in 0..SIZE {
                    if lit(shown.get(), x, y, phase.get()) {
                        cr.rectangle(x.into(), y.into(), 1.0, 1.0);
                    }
                }
            }
            cr.fill().ok();
        });
        mark.set(status);
        mark
    }

    pub(super) fn show(&self, status: Option<Status>) {
        self.root.set_visible(status.is_some());
        if let Some(status) = status {
            self.set(status);
        }
    }

    pub fn set(&self, status: Status) {
        self.root
            .remove_css_class(class(self.status.replace(status)));
        self.root.add_css_class(class(status));
        self.word.set_text(&format!("{:<4}", word(status)));
        self.root
            .update_property(&[gtk::accessible::Property::Label(&told(status))]);
        if status == Status::Running {
            self.tick();
        }
        self.pattern.queue_draw();
    }

    fn tick(&self) {
        let moving =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
        if !moving || self.ticking.replace(true) {
            return;
        }
        let (status, phase, ticking) = (
            self.status.clone(),
            self.phase.clone(),
            self.ticking.clone(),
        );
        let area = self.pattern.downgrade();
        glib::timeout_add_local(TICK, move || {
            match area.upgrade().filter(|_| status.get() == Status::Running) {
                Some(area) => {
                    phase.set(1 - phase.get());
                    area.queue_draw();
                    glib::ControlFlow::Continue
                }
                None => {
                    ticking.set(false);
                    glib::ControlFlow::Break
                }
            }
        });
    }

    pub fn status(&self) -> Status {
        self.status.get()
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }
}

fn pattern(class: &str, lit: impl Fn(i32, i32) -> bool + 'static) -> gtk::DrawingArea {
    let area = plain();
    area.add_css_class(class);
    area.set_draw_func(move |area, cr, width, height| {
        paint(area, cr);
        for y in 0..(height + UNIT - 1) / UNIT {
            for x in 0..(width + UNIT - 1) / UNIT {
                if lit(x, y) {
                    cr.rectangle(
                        (x * UNIT).into(),
                        (y * UNIT).into(),
                        UNIT.into(),
                        UNIT.into(),
                    );
                }
            }
        }
        cr.fill().ok();
    });
    area
}

pub fn dither(tone: Tone) -> gtk::DrawingArea {
    let level = tone.level();
    pattern("dither", move |x, y| {
        BAYER[y.rem_euclid(4) as usize][x.rem_euclid(4) as usize] < level
    })
}

pub fn hatch() -> gtk::DrawingArea {
    pattern("hatch", |x, y| (x + y) % 4 == 0)
}
