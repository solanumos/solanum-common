use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk4 as gtk;

use crate::look::room::grown;

const GAP: i32 = 16;
const BEFORE: i32 = 24;

mod imp {
    use std::cell::Cell;

    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};

    use super::{Laid, gtk};
    use gtk::prelude::*;

    #[derive(Default)]
    pub struct Line {
        pub(super) most: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Line {
        const NAME: &'static str = "SolanumRowLine";
        type Type = super::Line;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Line {}

    impl LayoutManagerImpl for Line {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            way: gtk::Orientation,
            size: i32,
        ) -> (i32, i32, i32, i32) {
            let laid = Laid::new(widget, self.most.get());
            let (least, usual) = laid.wide();
            if way == gtk::Orientation::Horizontal {
                return (least, usual, -1, -1);
            }
            let width = if size < 0 { usual } else { size };
            let high = laid.high(&laid.widths(width));
            (high, high, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let laid = Laid::new(widget, self.most.get());
            let widths = laid.widths(width);
            let text = laid.text(&widths);
            let mirrored = widget.direction() == gtk::TextDirection::Rtl;
            let mut x = 0;
            for (part, wide) in laid.parts.iter().zip(widths) {
                x += part.gap;
                let (top, high) = if part.widget.has_css_class("found") {
                    ((height - text) / 2, text)
                } else {
                    (0, height)
                };
                let own = part.most.min(wide);
                let at = if mirrored { width - x - own } else { x };
                let place = gdk::Rectangle::new(at, top, own, high);
                part.widget.size_allocate(&place, -1);
                x += wide;
            }
        }
    }
}

glib::wrapper! {
    pub struct Line(ObjectSubclass<imp::Line>) @extends gtk::LayoutManager;
}

struct Part {
    widget: gtk::Widget,
    gap: i32,
    least: i32,
    usual: i32,
    most: i32,
    text: bool,
}

struct Laid {
    parts: Vec<Part>,
}

impl Part {
    fn high(&self, wide: i32) -> i32 {
        let own = self.most.min(wide).max(self.least);
        self.widget.measure(gtk::Orientation::Vertical, own).1
    }
}

impl Laid {
    fn new(line: &gtk::Widget, most: i32) -> Laid {
        let children = std::iter::successors(line.first_child(), |child| child.next_sibling());
        let mut parts: Vec<Part> = Vec::new();
        for widget in children.filter(WidgetExt::should_layout) {
            let (least, usual, ..) = widget.measure(gtk::Orientation::Horizontal, -1);
            let text = widget.has_css_class("text");
            let gap = match parts.last() {
                None => 0,
                Some(before) if before.widget.has_css_class("found") => 0,
                Some(_) if widget.has_css_class("control") => BEFORE,
                Some(_) => GAP,
            };
            let most = if text {
                grown(line, most).max(least)
            } else {
                i32::MAX
            };
            parts.push(Part {
                gap,
                least,
                usual: usual.min(most),
                most,
                text,
                widget,
            });
        }
        Laid { parts }
    }

    fn wide(&self) -> (i32, i32) {
        let all =
            |size: fn(&Part) -> i32| self.parts.iter().map(|part| part.gap + size(part)).sum();
        (all(|part| part.least), all(|part| part.usual))
    }

    fn widths(&self, width: i32) -> Vec<i32> {
        let wanted = |part: &Part| if part.text { part.least } else { part.usual };
        let all: i32 = self.parts.iter().map(|part| part.gap + wanted(part)).sum();
        let mut spare = width - all;
        let mut widths = vec![0; self.parts.len()];
        for (part, wide) in self.parts.iter().zip(&mut widths).rev() {
            let give = (-spare).clamp(0, wanted(part) - part.least);
            spare += give;
            *wide = wanted(part) - give;
        }
        let text = self.parts.iter().position(|part| part.text);
        if let Some(text) = text {
            widths[text] += spare.max(0);
        }
        widths
    }

    fn high(&self, widths: &[i32]) -> i32 {
        let parts = self.parts.iter().zip(widths);
        parts
            .map(|(part, wide)| part.high(*wide))
            .max()
            .unwrap_or(0)
    }

    fn text(&self, widths: &[i32]) -> i32 {
        let mut parts = self.parts.iter().zip(widths);
        let text = parts.find(|(part, _)| part.text);
        text.map_or(0, |(part, wide)| part.high(*wide))
    }
}

impl Line {
    pub(super) fn new(most: i32) -> Line {
        let line: Line = glib::Object::new();
        line.imp().most.set(most);
        line
    }
}
