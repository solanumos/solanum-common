use std::cell::Cell;
use std::cell::OnceCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, graphene, pango};
use gtk4 as gtk;

const DOT: &str = "\u{25cf}";
const LONGEST: u16 = 1024;
const CARET: f32 = 1.0;
const PICKED: f32 = 0.3;
const SHOW: &str = "view-reveal-symbolic";
const HIDE: &str = "view-conceal-symbolic";

#[derive(Clone)]
pub struct Password {
    entry: gtk::PasswordEntry,
    real: gtk::PasswordEntryBuffer,
    quiet: Rc<Cell<bool>>,
}

impl Password {
    pub fn new(label: &str) -> Password {
        let entry = gtk::PasswordEntry::builder().show_peek_icon(false).build();
        entry.update_property(&[gtk::accessible::Property::Label(label)]);
        entry.set_enable_undo(false);
        let real = gtk::PasswordEntryBuffer::new();
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            keep(&text, &real);
            keep_in(&text);
            Letters::over(&entry, &text, &real);
            text.set_extra_menu(gio::MenuModel::NONE);
            text.action_set_enabled("misc.toggle-visibility", false);
        }
        Password {
            entry,
            real,
            quiet: Rc::default(),
        }
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.entry.upcast_ref()
    }

    pub(super) fn field(&self) -> &gtk::PasswordEntry {
        &self.entry
    }

    pub fn text(&self) -> String {
        self.real.text().to_string()
    }

    pub fn set_text(&self, words: &str) {
        self.quiet.set(true);
        self.entry.set_text(words);
        self.quiet.set(false);
    }

    pub fn clear(&self) {
        self.entry.set_text("");
        if let Some(letters) = self.entry.last_child().and_downcast::<Letters>() {
            letters.turn(false);
        }
    }

    pub fn ask(&self, words: &str) {
        self.entry.set_placeholder_text(Some(words));
        self.entry
            .update_property(&[gtk::accessible::Property::Label(words)]);
    }

    pub fn on_enter(&self, act: impl Fn(&str) + 'static) {
        let real = self.real.clone();
        self.entry.connect_activate(move |_| act(&real.text()));
    }

    pub fn on_change(&self, act: impl Fn(&str) + 'static) {
        let (real, quiet) = (self.real.clone(), self.quiet.clone());
        self.entry.connect_changed(move |_| {
            if !quiet.get() {
                act(&real.text());
            }
        });
    }

    pub fn set_editable(&self, on: bool) {
        self.entry.set_editable(on);
    }

    pub fn focus(&self) -> bool {
        self.entry.grab_focus()
    }
}

fn keep(text: &gtk::Text, real: &gtk::PasswordEntryBuffer) {
    let dotting = Rc::new(Cell::new(false));
    let kept = real.clone();
    text.connect_insert_text(move |text, typed, at| {
        if dotting.get() {
            return;
        }
        text.stop_signal_emission_by_name("insert-text");
        let line = typed.split(['\n', '\r']).next().unwrap_or_default();
        let room = LONGEST.saturating_sub(kept.length());
        let taken: String = line.chars().take(room.into()).collect();
        let place = u16::try_from(*at).unwrap_or(u16::MAX).min(kept.length());
        let count = kept.insert_text(place, taken);
        *at = place.into();
        dotting.set(true);
        text.insert_text(&DOT.repeat(count.into()), at);
        dotting.set(false);
    });
    let kept = real.clone();
    text.connect_delete_text(move |_, from, to| {
        let place = |at: i32| u16::try_from(at).unwrap_or(u16::MAX).min(kept.length());
        let (from, to) = (place(from), place(to));
        kept.delete_text(from, Some(to.saturating_sub(from)));
    });
    let kept = real.clone();
    text.connect_changed(move |text| {
        if dots(text) != usize::from(kept.length()) {
            kept.delete_text(0, None);
            text.set_text("");
        }
    });
}

fn dots(text: &gtk::Text) -> usize {
    EditableExt::text(text).chars().count()
}

fn keep_in(text: &gtk::Text) {
    for signal in ["copy-clipboard", "cut-clipboard"] {
        text.connect_local(signal, false, move |values| {
            let text = values.first()?.get::<gtk::Text>().ok()?;
            text.stop_signal_emission_by_name(signal);
            None
        });
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Letters {
        pub(super) text: glib::WeakRef<gtk::Text>,
        pub(super) eye: glib::WeakRef<gtk::Image>,
        pub(super) shown: Cell<bool>,
        pub(super) real: OnceCell<gtk::PasswordEntryBuffer>,
        from: Cell<f32>,
        left: Cell<f32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Letters {
        const NAME: &'static str = "SolanumLetters";
        type Type = super::Letters;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("letters");
            class.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Letters {}

    impl Letters {
        fn slid(&self, caret: f32, wide: f32, room: f32) -> f32 {
            let most = (wide + CARET - room).max(0.0);
            let from = self.from.get().min(caret).max(caret + CARET - room);
            let from = from.clamp(0.0, most);
            self.from.set(from);
            from
        }

        fn laid(&self) -> Option<(glib::GString, pango::Layout)> {
            let words = self.real.get()?.text();
            let layout = self.obj().create_pango_layout(Some(&words));
            layout.set_single_paragraph_mode(true);
            Some((words, layout)).filter(|(words, _)| !words.is_empty())
        }

        pub(super) fn place(&self, x: f64) -> Option<i32> {
            let (words, layout) = self.laid()?;
            let along = (x as f32 - self.left.get()) * pango::SCALE as f32;
            let (_, byte, after) = layout.xy_to_index(along as i32, 0);
            let before = words.get(..usize::try_from(byte).ok()?)?;
            i32::try_from(before.chars().count())
                .ok()?
                .checked_add(after)
        }

        fn draw(&self, snapshot: &gtk::Snapshot, text: &gtk::Text, room: &graphene::Rect) {
            let own = self.obj();
            let Some((words, layout)) = self.laid() else {
                return;
            };
            let byte = |place: i32| {
                let mut all = words.char_indices().map(|(at, _)| at);
                let place = usize::try_from(place).unwrap_or(usize::MAX);
                all.nth(place).unwrap_or(words.len()) as i32
            };
            let points = |units: i32| units as f32 / pango::SCALE as f32;
            let (wide, high) = layout.pixel_size();
            let (wide, high) = (wide as f32, high as f32);
            let caret = points(layout.cursor_pos(byte(text.position())).0.x());
            let from = self.slid(caret, wide, room.width());
            let right = text.direction() == gtk::TextDirection::Rtl;
            let left = match right && wide + CARET <= room.width() {
                true => room.x() + room.width() - wide - CARET,
                false => room.x() - from,
            };
            self.left.set(left - room.x());
            let top = room.y() + ((room.height() - high) / 2.0).round();
            let ink = own.color();
            if let Some((start, end)) = text.selection_bounds() {
                let line = layout.line_readonly(0);
                let ranges = line.map(|line| line.x_ranges(byte(start), byte(end)));
                for range in ranges.unwrap_or_default().chunks_exact(2) {
                    let (one, other) = (points(range[0]), points(range[1]));
                    let picked = graphene::Rect::new(left + one, top, other - one, high);
                    snapshot.append_color(&ink.with_alpha(PICKED), &picked);
                }
            }
            snapshot.save();
            snapshot.translate(&graphene::Point::new(left, top));
            snapshot.append_layout(&layout, &ink);
            snapshot.restore();
            if text.has_focus() {
                let caret = graphene::Rect::new(left + caret, top, CARET, high);
                snapshot.append_color(&ink, &caret);
            }
        }
    }

    impl WidgetImpl for Letters {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let text = self.text.upgrade().filter(|_| self.shown.get());
            let Some(text) = text else {
                return;
            };
            if let Some(room) = text.compute_bounds(&*self.obj()) {
                snapshot.push_clip(&room);
                self.draw(snapshot, &text, &room);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct Letters(ObjectSubclass<imp::Letters>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn eye(text: &gtk::Text, letters: &Letters) -> gtk::Image {
    let eye: gtk::Image = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Presentation)
        .property("icon-name", SHOW)
        .build();
    eye.add_css_class("right");
    let click = gtk::GestureClick::new();
    let (text, letters) = (text.downgrade(), letters.downgrade());
    click.connect_pressed(move |click, _, _, _| {
        click.set_state(gtk::EventSequenceState::Claimed);
        if let (Some(text), Some(letters)) = (text.upgrade(), letters.upgrade()) {
            text.grab_focus_without_selecting();
            letters.turn(!letters.imp().shown.get());
        }
    });
    eye.add_controller(click);
    eye
}

impl Letters {
    fn over(entry: &gtk::PasswordEntry, text: &gtk::Text, real: &gtk::PasswordEntryBuffer) {
        let letters: Letters = glib::Object::new();
        letters.set_can_target(false);
        letters.imp().text.set(Some(text));
        let _ = letters.imp().real.set(real.clone());
        let eye = eye(text, &letters);
        letters.imp().eye.set(Some(&eye));
        eye.set_parent(entry);
        letters.set_parent(entry);
        entry.set_layout_manager(Some(gtk::BoxLayout::new(gtk::Orientation::Horizontal)));
        entry.set_hexpand(false);
        text.set_hexpand(true);
        let drawn = letters.downgrade();
        let draw = Rc::new(move || {
            if let Some(letters) = drawn.upgrade() {
                letters.cover();
            }
        });
        let redraw = draw.clone();
        text.connect_changed(move |_| redraw());
        let redraw = draw.clone();
        text.connect_cursor_position_notify(move |_| redraw());
        text.connect_selection_bound_notify(move |_| draw());
        let shown = letters.downgrade();
        text.connect_has_focus_notify(move |text| {
            if let Some(letters) = shown.upgrade() {
                letters.turn(letters.imp().shown.get() && text.has_focus());
            }
        });
        let pointed = letters.downgrade();
        let click = gtk::GestureClick::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        click.connect_pressed(move |click, _, x, _| {
            let letters: Option<Letters> = pointed.upgrade();
            let Some(text) = click.widget().and_downcast::<gtk::Text>() else {
                return;
            };
            let letters = letters.filter(|letters| letters.imp().shown.get());
            if let Some(place) = letters.and_then(|letters| letters.imp().place(x)) {
                click.set_state(gtk::EventSequenceState::Claimed);
                text.grab_focus_without_selecting();
                text.set_position(place);
            }
        });
        text.add_controller(click);
        entry.connect_destroy(move |_| {
            for child in [eye.upcast_ref::<gtk::Widget>(), letters.upcast_ref()] {
                if child.parent().is_some() {
                    child.unparent();
                }
            }
        });
    }

    fn turn(&self, on: bool) {
        self.imp().shown.set(on);
        if let Some(eye) = self.imp().eye.upgrade() {
            eye.set_icon_name(Some(if on { HIDE } else { SHOW }));
        }
        if let Some(entry) = self.parent() {
            match on {
                true => entry.add_css_class("shown"),
                false => entry.remove_css_class("shown"),
            }
        }
        self.cover();
    }

    fn cover(&self) {
        let imp = self.imp();
        let written = imp.real.get().is_some_and(|real| real.length() > 0);
        if let Some(text) = imp.text.upgrade() {
            let covered = imp.shown.get() && written;
            text.set_opacity(if covered { 0.0 } else { 1.0 });
        }
        self.queue_draw();
    }
}
