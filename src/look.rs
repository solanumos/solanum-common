mod css;
mod dialog;
mod frame;
mod layer;
mod marks;
mod row;

use std::sync::OnceLock;

pub use dialog::{choose, input, password};
pub use frame::{Frame, Page};
pub use gtk4 as gtk;
pub use gtk4_layer_shell as layer_shell;
pub use layer::{Edge, Layer, layer, reserve};
pub use marks::{Mark, Tone, dither, hatch};
pub use row::Row;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::words::t;

static NAME: OnceLock<String> = OnceLock::new();

type Heard = std::rc::Rc<dyn Fn(&str)>;
type Hint = (String, String);

pub fn start(app: &gtk::Application, name: &str) {
    glib::unsetenv("GTK_THEME");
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

trait Weakly<T> {
    fn with<R: Default>(&self, act: impl FnOnce(T) -> R) -> R;
}

impl<T: ObjectType> Weakly<T> for glib::WeakRef<T> {
    fn with<R: Default>(&self, act: impl FnOnce(T) -> R) -> R {
        self.upgrade().map_or_else(R::default, act)
    }
}
