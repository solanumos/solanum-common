use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{BESIDE, Control, Row};
use crate::awk;
use crate::look::{Hint, Weakly, across, caption, said};

const SETTLE: Duration = Duration::from_millis(400);
const READING: usize = 11;

struct Slider {
    scale: gtk::Scale,
    reading: gtk::Label,
    unit: RefCell<String>,
    least: Cell<usize>,
    settle: RefCell<Option<glib::SourceId>>,
}

impl Slider {
    fn snapped(&self) -> f64 {
        let range = self.scale.adjustment();
        let (low, step) = (range.lower(), range.step_increment());
        let value = low + ((self.scale.value() - low) / step).round() * step;
        (value.clamp(low, range.upper()) * 100.0).round() / 100.0
    }

    fn shown(&self, value: f64) -> String {
        match self.unit.borrow().as_str() {
            "" => awk::text(value),
            "%" => format!("{}%", awk::text(value)),
            unit => format!("{} {unit}", awk::text(value)),
        }
    }

    fn read(&self) {
        let range = self.scale.adjustment();
        let widest = [range.lower(), range.upper()].map(|end| self.shown(end).chars().count());
        self.reading
            .set_width_chars(widest[0].max(widest[1]).max(self.least.get()) as i32);
        self.reading.set_text(&self.shown(self.snapped()));
    }

    fn wait(&self) {
        if let Some(waiting) = self.settle.take() {
            waiting.remove();
        }
    }

    fn slid(&self, row: &Row) {
        self.read();
        self.wait();
        if row.state().quiet.get() {
            return;
        }
        let weak = row.downgrade();
        let id = glib::timeout_add_local_once(SETTLE, move || {
            weak.with(|row| row.with(|slider: &Slider| slider.settled(&row)));
        });
        self.settle.replace(Some(id));
    }

    fn hidden(&self, row: &Row) {
        if let Some(waiting) = self.settle.take() {
            waiting.remove();
            self.settled(row);
        }
    }

    fn settled(&self, row: &Row) {
        self.settle.take();
        let snapped = self.snapped();
        row.quietly(|| self.scale.set_value(snapped));
        row.report(awk::text(snapped));
    }
}

impl Control for Slider {
    fn set(&self, value: &str) -> Option<String> {
        let number = value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())?;
        self.wait();
        self.scale.set_value(number);
        self.read();
        Some(awk::text(self.snapped()))
    }

    fn hints(&self, _: bool) -> Vec<Hint> {
        said(&[("Left Right", "change")])
    }

    fn key(&self, row: &Row, key: gdk::Key, _: bool) -> bool {
        let Some(direction) = across(key) else {
            return false;
        };
        self.wait();
        let next = self.snapped() + f64::from(direction) * self.scale.adjustment().step_increment();
        row.quietly(|| self.scale.set_value(next));
        self.read();
        row.report(awk::text(self.snapped()));
        true
    }

    fn spoken(&self, _: &str) -> String {
        self.shown(self.snapped())
    }

    fn unit(&self, unit: &str) {
        self.unit.replace(unit.to_string());
        self.read();
    }

    fn sentence(&self) -> i32 {
        BESIDE
    }

    fn folds(&self) -> bool {
        true
    }

    fn slim(&self, row: &Row, text: &gtk::Widget) {
        let name = &row.state().name;
        name.set_max_width_chars(1);
        name.set_wrap(false);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.set_hexpand(false);
        self.scale.set_hexpand(true);
        self.least.set(0);
        self.read();
    }
}

impl Row {
    pub fn slider(label: &str, min: f64, max: f64, step: f64, value: f64) -> Row {
        let step = if step > 0.0 { step } else { 1.0 };
        let max = if max > min { max } else { min + step };
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
        scale.set_value(value);
        scale.set_draw_value(false);
        scale.set_focusable(false);
        let reading = caption("", "reading");
        reading.set_wrap(false);
        reading.set_xalign(1.0);
        let slider = Slider {
            scale: scale.clone(),
            reading: reading.clone(),
            unit: RefCell::default(),
            least: Cell::new(READING),
            settle: RefCell::default(),
        };
        slider.read();
        let value = awk::text(slider.snapped());
        let widgets = [scale.upcast_ref(), reading.upcast_ref()];
        let row = Row::build(label, "slider", value, slider, &widgets);
        row.labels(&scale);
        let weak = row.downgrade();
        scale.connect_value_changed(move |_| {
            weak.with(|row| row.with(|slider: &Slider| slider.slid(&row)));
        });
        row.connect_unmap(|row| row.with(|slider: &Slider| slider.hidden(row)));
        row
    }
}
