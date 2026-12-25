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
        Status::Running => t("Running", &[]),
        Status::NotRun => t("Not yet", &[]),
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
        Status::NotRun => t("Not yet", &[]),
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
struct Beat {
    status: Rc<Cell<Status>>,
    phase: Rc<Cell<i32>>,
    ticking: Rc<Cell<bool>>,
}

impl Beat {
    fn goes(&self, area: &gtk::DrawingArea) -> bool {
        area.is_mapped() && self.status.get() == Status::Running
    }

    fn start(&self, area: &gtk::DrawingArea) {
        let moves = gtk::Settings::default().is_none_or(|all| all.is_gtk_enable_animations());
        if !moves || !self.goes(area) || self.ticking.replace(true) {
            return;
        }
        let (beat, area) = (self.clone(), area.downgrade());
        glib::timeout_add_local(TICK, move || {
            let area = area.upgrade().filter(|area| beat.goes(area));
            let Some(area) = area else {
                beat.ticking.set(false);
                return glib::ControlFlow::Break;
            };
            beat.phase.set(1 - beat.phase.get());
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

#[derive(Clone)]
pub struct Mark {
    root: gtk::Box,
    pattern: gtk::DrawingArea,
    word: gtk::Label,
    beat: Beat,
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
        pattern.add_css_class("sign");
        pattern.set_content_width(SIZE);
        pattern.set_content_height(SIZE);
        pattern.set_valign(gtk::Align::Center);
        let word = gtk::Label::new(None);
        word.add_css_class("word");
        word.set_xalign(0.0);
        word.update_state(&[gtk::accessible::State::Hidden(true)]);
        root.append(&pattern);
        root.append(&word);
        let mark = Mark {
            root,
            pattern,
            word,
            beat: Beat {
                status: Rc::new(Cell::new(status)),
                phase: Rc::default(),
                ticking: Rc::default(),
            },
        };
        let beat = mark.beat.clone();
        mark.pattern.set_draw_func(move |area, cr, width, height| {
            paint(area, cr);
            let times = (width.min(height) / SIZE).max(1);
            let [left, top] = [width, height].map(|room| (room - SIZE * times) / 2);
            for y in 0..SIZE {
                for x in 0..SIZE {
                    if lit(beat.status.get(), x, y, beat.phase.get()) {
                        cr.rectangle(
                            (left + x * times).into(),
                            (top + y * times).into(),
                            times.into(),
                            times.into(),
                        );
                    }
                }
            }
            cr.fill().ok();
        });
        let beat = mark.beat.clone();
        mark.pattern.connect_map(move |area| beat.start(area));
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
            .remove_css_class(class(self.beat.status.replace(status)));
        self.root.add_css_class(class(status));
        self.word.set_text(&word(status));
        self.root
            .update_property(&[gtk::accessible::Property::Label(&told(status))]);
        self.beat.start(&self.pattern);
        self.pattern.queue_draw();
    }

    pub fn status(&self) -> Status {
        self.beat.status.get()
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
