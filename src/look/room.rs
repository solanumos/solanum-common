use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

const DOTS: f64 = 96.0 * 1024.0;
const COLUMN: i32 = 720;
const EDGE: i32 = 16;

mod imp {
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};

    use super::{column, gtk};
    use gtk::prelude::*;

    #[derive(Default)]
    pub struct Room;

    #[glib::object_subclass]
    impl ObjectSubclass for Room {
        const NAME: &'static str = "SolanumRoom";
        type Type = super::Room;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Room {}

    fn inner(child: &gtk::Widget, width: i32) -> i32 {
        if width < 0 {
            return width;
        }
        let least = child.measure(gtk::Orientation::Horizontal, -1).0;
        width.min(column(child)).max(least)
    }

    impl LayoutManagerImpl for Room {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            way: gtk::Orientation,
            size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else {
                return (0, 0, -1, -1);
            };
            if way == gtk::Orientation::Vertical {
                let (least, usual, ..) = child.measure(way, inner(&child, size));
                return (least, usual, -1, -1);
            }
            let (least, usual, ..) = child.measure(way, size);
            (least, inner(&child, usual).max(least), -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(child) = widget.first_child() else {
                return;
            };
            let inner = inner(&child, width);
            let place = gdk::Rectangle::new((width - inner) / 2, 0, inner, height);
            child.size_allocate(&place, -1);
        }
    }
}

glib::wrapper! {
    pub struct Room(ObjectSubclass<imp::Room>) @extends gtk::LayoutManager;
}

pub(super) fn grown(widget: &impl IsA<gtk::Widget>, size: i32) -> i32 {
    let dots = widget.settings().gtk_xft_dpi();
    if dots <= 0 {
        return size;
    }
    (f64::from(size) * f64::from(dots) / DOTS).round() as i32
}

pub(super) fn column(widget: &impl IsA<gtk::Widget>) -> i32 {
    grown(widget, COLUMN) + 2 * EDGE
}

pub(super) fn middle(child: &impl IsA<gtk::Widget>, class: &str) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class(class);
    root.set_layout_manager(Some(glib::Object::new::<Room>()));
    root.append(child);
    root
}
