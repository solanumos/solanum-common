mod css;

pub use gtk4 as gtk;
pub use gtk4_layer_shell as layer_shell;

use gtk::glib;
use gtk::prelude::*;

pub fn start(app: &gtk::Application, name: &str) {
    glib::unsetenv("GTK_THEME");
    if gtk::is_initialized_main_thread() {
        css::start(app, name);
        return;
    }
    let name = name.to_string();
    app.connect_startup(move |app| css::start(app, &name));
}
