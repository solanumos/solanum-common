use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk4 as gtk;

use super::caption;
use super::room::column;

const GAP: i32 = 16;
const LINE: i32 = 4;
const EDGE: i32 = 32;

mod imp {
    use std::cell::Cell;

    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};

    use super::{EDGE, LINE, aside, column, gtk, stacked, tall, wide};
    use gtk::prelude::*;

    #[derive(Default)]
    pub struct Lines {
        pub(super) column: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Lines {
        const NAME: &'static str = "SolanumHintLines";
        type Type = super::Lines;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Lines {}

    fn pair(widget: &gtk::Widget) -> Option<[gtk::Widget; 2]> {
        Some([widget.first_child()?, widget.last_child()?])
    }

    impl Lines {
        fn inner(&self, widget: &gtk::Widget, width: i32) -> i32 {
            match self.column.get() {
                true => width.min(column(widget) - 2 * EDGE),
                false => width,
            }
        }
    }

    impl LayoutManagerImpl for Lines {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            way: gtk::Orientation,
            size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(pair) = pair(widget) else {
                return (0, 0, -1, -1);
            };
            let [own, always] = pair.each_ref().map(wide);
            if way == gtk::Orientation::Horizontal {
                return (own.0.max(always.0), own.1 + aside(always.1), -1, -1);
            }
            let size = self.inner(widget, size);
            let high = if stacked(&pair, size) {
                tall(&pair[0], size) + LINE + tall(&pair[1], size)
            } else {
                let room = match size < 0 {
                    true => size,
                    false => (size - aside(always.1)).max(0),
                };
                tall(&pair[0], room).max(tall(&pair[1], -1))
            };
            (high, high, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(pair) = pair(widget) else {
                return;
            };
            let [own, always] = &pair;
            let whole = width;
            let width = self.inner(widget, width);
            let start = (whole - width) / 2;
            let mirrored = widget.direction() == gtk::TextDirection::Rtl;
            let place = |part: &gtk::Widget, [x, y, wide, high]: [i32; 4]| {
                let at = if mirrored { width - x - wide } else { x };
                part.size_allocate(&gdk::Rectangle::new(start + at, y, wide, high), -1);
            };
            if stacked(&pair, width) {
                let top = tall(own, width);
                place(own, [0, 0, width, top]);
                place(always, [0, top + LINE, width, height - top - LINE]);
            } else {
                let (least, usual) = wide(always);
                let side = usual.min(width).max(least);
                place(own, [0, 0, (width - aside(side)).max(0), height]);
                place(always, [width - side, 0, side, height]);
            }
        }
    }
}

gtk::glib::wrapper! {
    pub struct Lines(ObjectSubclass<imp::Lines>) @extends gtk::LayoutManager;
}

fn wide(widget: &gtk::Widget) -> (i32, i32) {
    let (least, usual, ..) = widget.measure(gtk::Orientation::Horizontal, -1);
    (least, usual)
}

fn tall(widget: &gtk::Widget, width: i32) -> i32 {
    widget.measure(gtk::Orientation::Vertical, width).1
}

fn aside(width: i32) -> i32 {
    if width > 0 { width + GAP } else { 0 }
}

fn stacked([own, always]: &[gtk::Widget; 2], width: i32) -> bool {
    let (own, always) = (wide(own).1, wide(always).1);
    width >= 0 && own > 0 && always > 0 && own + aside(always) > width
}

#[derive(Clone)]
pub struct Hints {
    root: gtk::Box,
    own: gtk::FlowBox,
    always: gtk::Box,
}

impl Default for Hints {
    fn default() -> Hints {
        Hints::new()
    }
}

impl Hints {
    pub fn new() -> Hints {
        let own = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .can_focus(false)
            .halign(gtk::Align::Start)
            .column_spacing(GAP as u32)
            .row_spacing(LINE as u32)
            .build();
        let always = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        always.set_valign(gtk::Align::Start);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.set_layout_manager(Some(gtk::glib::Object::new::<Lines>()));
        root.add_css_class("hints");
        root.append(&own);
        root.append(&always);
        Hints { root, own, always }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub(super) fn centre(&self) {
        let lines = self.root.layout_manager().and_downcast::<Lines>();
        if let Some(lines) = lines {
            lines.imp().column.set(true);
            lines.layout_changed();
        }
    }

    pub fn tell(&self, own: &[(&str, &str)], always: &[(&str, &str)]) {
        self.own.remove_all();
        self.own
            .set_max_children_per_line(u32::try_from(own.len().max(1)).unwrap_or(1));
        for pair in own {
            self.own.append(&shown(pair));
        }
        while let Some(child) = self.always.first_child() {
            self.always.remove(&child);
        }
        for pair in always {
            self.always.append(&shown(pair));
        }
    }
}

fn shown((keys, word): &(&str, &str)) -> gtk::Box {
    let pair = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    for key in keys.split_whitespace() {
        let cap = caption(key, "key");
        cap.set_wrap(false);
        pair.append(&cap);
    }
    let said = caption(word, "hint");
    said.set_wrap(false);
    pair.append(&said);
    pair
}
