use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;

use crate::theme::Theme;
use crate::{config, fs, log, paths};

const TEMPLATE: &str = include_str!("../../templates/gtk.css");
const MOST: u64 = 1 << 20;
const SETTLE: Duration = Duration::from_millis(100);

struct Sheet {
    name: String,
    provider: gtk::CssProvider,
    text: RefCell<String>,
}

pub(super) fn start(app: &gtk::Application, name: &str) {
    let Some(display) = gdk::Display::default() else {
        log::warn("there's no display, so the look isn't loaded");
        return;
    };
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_theme_name(Some("Empty"));
        settings.set_gtk_font_rendering(gtk::FontRendering::Manual);
        settings.set_gtk_xft_antialias(1);
        settings.set_gtk_xft_hinting(1);
        settings.set_gtk_xft_hintstyle(Some("hintslight"));
    }
    let mut sheets = vec![sheet(
        &display,
        "common",
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    )];
    if name != "common" {
        sheets.push(sheet(&display, name, gtk::STYLE_PROVIDER_PRIORITY_USER + 2));
    }
    let sheets = Rc::new(sheets);
    reload(&sheets);
    watch(app, sheets);
    super::dialog::listen();
}

fn sheet(display: &gdk::Display, name: &str, priority: u32) -> Sheet {
    let provider = gtk::CssProvider::new();
    let owner = name.to_string();
    provider.connect_parsing_error(move |_, section, error| {
        log::warn(format_args!("{owner}'s gtk.css, {section}: {error}"));
    });
    gtk::style_context_add_provider_for_display(display, &provider, priority);
    Sheet {
        name: name.to_string(),
        provider,
        text: RefCell::default(),
    }
}

fn read(name: &str) -> Option<String> {
    let path = config::find(name, "gtk.css")?;
    fs::read_text(&path, MOST)
        .map_err(|error| log::warn(format_args!("{}: {error}", path.display())))
        .ok()
}

fn common() -> String {
    read("common").unwrap_or_else(|| {
        Theme::current().fill(TEMPLATE).unwrap_or_else(|error| {
            log::warn(format_args!("{error}; the default theme's look is used"));
            Theme::default().fill(TEMPLATE).unwrap_or_default()
        })
    })
}

fn reload(sheets: &[Sheet]) {
    for sheet in sheets {
        let text = if sheet.name == "common" {
            common()
        } else {
            read(&sheet.name).unwrap_or_default()
        };
        if *sheet.text.borrow() != text {
            sheet.provider.load_from_string(&text);
            sheet.text.replace(text);
        }
    }
}

fn theme(file: Option<&gio::File>) -> bool {
    file.and_then(|file| file.basename())
        .is_some_and(|name| name.as_os_str() == "theme")
}

fn watch(app: &gtk::Application, sheets: Rc<Vec<Sheet>>) {
    let folder = paths::state();
    if let Err(error) = std::fs::create_dir_all(&folder) {
        log::warn(format_args!("{}: {error}", folder.display()));
    }
    let monitor = match gio::File::for_path(&folder)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    {
        Ok(monitor) => monitor,
        Err(error) => {
            log::warn(format_args!(
                "{}: {error}; the look won't follow a theme change",
                folder.display()
            ));
            return;
        }
    };
    let waiting = Rc::new(Cell::new(false));
    monitor.connect_changed(move |_, file, other, _| {
        if waiting.get() || !(theme(Some(file)) || theme(other)) {
            return;
        }
        waiting.set(true);
        let sheets = sheets.clone();
        let waiting = waiting.clone();
        glib::timeout_add_local_once(SETTLE, move || {
            waiting.set(false);
            reload(&sheets);
        });
    });
    app.connect_shutdown(move |_| {
        monitor.cancel();
    });
}
