use gtk::prelude::*;
use gtk4 as gtk;

const GAP: i32 = 8;
const LINE: i32 = 4;

mod imp {
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};
    use gtk4 as gtk;

    use super::{GAP, LINE, Parts, stand, tall};

    #[derive(Default)]
    pub struct Title;

    #[glib::object_subclass]
    impl ObjectSubclass for Title {
        const NAME: &'static str = "SolanumTitle";
        type Type = super::Title;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Title {}

    impl LayoutManagerImpl for Title {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            way: gtk::Orientation,
            size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(parts) = Parts::of(widget) else {
                return (0, 0, -1, -1);
            };
            if way == gtk::Orientation::Horizontal {
                let least = parts.least.max(parts.wide());
                return (least, least.max(parts.whole()), -1, -1);
            }
            let words = parts.words.iter().map(|(word, _)| tall(word, -1)).max();
            let high = match words {
                None => tall(&parts.name, size),
                Some(words) if parts.fits(size) => tall(&parts.name, -1).max(words),
                Some(words) => tall(&parts.name, size) + LINE + words,
            };
            (high, high, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(parts) = Parts::of(widget) else {
                return;
            };
            let mirrored = widget.direction() == gtk::TextDirection::Rtl;
            let place = |widget: &gtk::Widget, [x, y, wide, high]: [i32; 4]| {
                let x = if mirrored { width - x - wide } else { x };
                widget.size_allocate(&gdk::Rectangle::new(x, y, wide, high), -1);
            };
            if parts.words.is_empty() {
                place(&parts.name, [0, 0, width, height]);
                return;
            }
            let beside = parts.fits(width);
            let name = if beside { parts.usual } else { width };
            let high = tall(&parts.name, name);
            let (mut x, top) = match beside {
                true => (name + GAP, (height - high) / 2),
                false => (0, high + LINE),
            };
            place(&parts.name, [0, if beside { top } else { 0 }, name, high]);
            for (word, wide) in &parts.words {
                let own = tall(word, -1);
                let down = if beside { stand(&parts.name, word) } else { 0 };
                let y = (top + down).clamp(0, (height - own).max(0));
                place(word, [x, y, *wide, own]);
                x += wide + GAP;
            }
        }
    }
}

gtk::glib::wrapper! {
    pub struct Title(ObjectSubclass<imp::Title>) @extends gtk::LayoutManager;
}

struct Parts {
    name: gtk::Widget,
    least: i32,
    usual: i32,
    words: Vec<(gtk::Widget, i32)>,
}

fn tall(widget: &gtk::Widget, width: i32) -> i32 {
    widget.measure(gtk::Orientation::Vertical, width).1
}

fn stand(name: &gtk::Widget, word: &gtk::Widget) -> i32 {
    let [name, word] = [name, word].map(|widget| {
        let (_, high, _, base) = widget.measure(gtk::Orientation::Vertical, -1);
        (high, base)
    });
    match name.1.min(word.1) < 0 {
        true => (name.0 - word.0) / 2,
        false => name.1 - word.1,
    }
}

impl Parts {
    fn of(widget: &gtk::Widget) -> Option<Parts> {
        let name = widget.first_child()?;
        let (least, usual, ..) = name.measure(gtk::Orientation::Horizontal, -1);
        let next = |word: &gtk::Widget| word.next_sibling();
        let words = std::iter::successors(name.next_sibling(), next);
        let words = words.filter(|word| word.should_layout()).map(|word| {
            let wide = word.measure(gtk::Orientation::Horizontal, -1).1;
            (word, wide)
        });
        Some(Parts {
            least,
            usual,
            words: words.collect(),
            name,
        })
    }

    fn wide(&self) -> i32 {
        let words = self.words.iter().map(|(_, wide)| wide + GAP);
        (words.sum::<i32>() - GAP).max(0)
    }

    fn whole(&self) -> i32 {
        let words = self.words.iter().map(|(_, wide)| wide + GAP);
        self.usual + words.sum::<i32>()
    }

    fn fits(&self, width: i32) -> bool {
        width < 0 || self.whole() <= width
    }
}
