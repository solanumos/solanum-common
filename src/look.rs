mod css;
mod dialog;
mod frame;
mod held;
mod hints;
mod layer;
mod marks;
mod pane;
mod password;
mod room;
mod row;
mod screen;
mod slide;

use std::sync::OnceLock;

pub use dialog::{choose, choose_or, confirm, input, input_as, input_or, password, password_as};
pub use frame::{Frame, Heading, Page, SIDE, WeakPage};
pub use gtk4 as gtk;
pub use gtk4_layer_shell as layer_shell;
pub use held::spent;
pub use hints::Hints;
pub use layer::{Edge, Layer, layer, reserve};
pub use marks::{Mark, Tone, dither, hatch};
pub use pane::Pane;
pub use password::Password;
pub use row::Row;
pub use screen::stay;
pub use slide::{Slide, Span, Stops};

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::words::t;

static NAME: OnceLock<String> = OnceLock::new();

type Heard = std::rc::Rc<dyn Fn(&str)>;
type Hint = (String, String);

pub fn start(app: &gtk::Application, name: &str) {
    let _ = NAME.set(name.to_string());
    if gtk::is_initialized_main_thread() {
        css::start(app, name);
        return;
    }
    let name = name.to_string();
    app.connect_startup(move |app| css::start(app, &name));
}

fn name() -> &'static str {
    NAME.get().map_or("look", String::as_str)
}

fn caption(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

fn coded(label: &gtk::Label, text: &str) {
    let mut plain = String::with_capacity(text.len());
    let list = gtk::pango::AttrList::new();
    let theme = crate::theme::Theme::current();
    let family = theme.value("code").unwrap_or("monospace");
    for (at, part) in text.split('`').enumerate() {
        let start = plain.len() as u32;
        plain.push_str(part);
        if at % 2 == 1 {
            let mut face = gtk::pango::AttrString::new_family(family);
            face.set_start_index(start);
            face.set_end_index(plain.len() as u32);
            list.insert(face);
        }
    }
    label.set_text(&plain);
    label.set_attributes(Some(&list));
}

pub fn put(label: &gtk::Label, text: &str) {
    if text.matches('`').count() >= 2 {
        coded(label, text);
    } else {
        label.set_attributes(None);
        label.set_text(text);
    }
}

pub fn search() -> gtk::SearchEntry {
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&t("Type to search", &[])));
    search.update_property(&[gtk::accessible::Property::Label(&t("Search", &[]))]);
    if let Some(clear) = search.last_child().and_downcast::<gtk::Image>() {
        clear.set_icon_name(Some("window-close-symbolic"));
    }
    search
}

fn said(table: &[(&str, &str)]) -> Vec<Hint> {
    table
        .iter()
        .map(|(keys, word)| (keys.to_string(), t(word, &[])))
        .collect()
}

fn across(key: gdk::Key) -> Option<i32> {
    match key {
        gdk::Key::Left | gdk::Key::KP_Left => Some(-1),
        gdk::Key::Right | gdk::Key::KP_Right => Some(1),
        _ => None,
    }
}

fn down(key: gdk::Key) -> Option<i32> {
    match key {
        gdk::Key::Up | gdk::Key::KP_Up => Some(-1),
        gdk::Key::Down | gdk::Key::KP_Down => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Leap {
    way: i32,
    whole: bool,
}

fn leap(key: gdk::Key) -> Option<Leap> {
    use gdk::Key;
    let (way, whole) = match key {
        Key::Page_Up | Key::KP_Page_Up => (-1, false),
        Key::Page_Down | Key::KP_Page_Down => (1, false),
        Key::Home | Key::KP_Home => (-1, true),
        Key::End | Key::KP_End => (1, true),
        _ => return None,
    };
    Some(Leap { way, whole })
}

fn enters(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(key, Key::Return | Key::KP_Enter | Key::ISO_Enter)
}

fn spaces(key: gdk::Key) -> bool {
    matches!(key, gdk::Key::space | gdk::Key::KP_Space)
}

fn press(widget: &gtk::Widget) -> bool {
    match widget.downcast_ref::<gtk::Button>() {
        Some(button) if button.is_sensitive() => button.emit_clicked(),
        Some(_) => return false,
        None => return widget.activate(),
    }
    true
}

trait Weakly<T> {
    fn with<R: Default>(&self, act: impl FnOnce(T) -> R) -> R;
}

impl<T: ObjectType> Weakly<T> for glib::WeakRef<T> {
    fn with<R: Default>(&self, act: impl FnOnce(T) -> R) -> R {
        self.upgrade().map_or_else(R::default, act)
    }
}
