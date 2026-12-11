mod css;
mod layer;
mod marks;

use std::sync::OnceLock;

pub use gtk4 as gtk;
pub use gtk4_layer_shell as layer_shell;
pub use layer::{Edge, Layer, layer, reserve};
pub use marks::{Mark, Tone, dither, hatch};

use gtk::glib;
use gtk::prelude::*;

static NAME: OnceLock<String> = OnceLock::new();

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
