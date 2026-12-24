use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use gtk4_layer_shell::{KeyboardMode, LayerShell};

use crate::log;
use crate::sway::{Fallible, Node, NodeType, Sway};

const STAYS: &str = "stays";
const TRIES: usize = 5;
const SOON: Duration = Duration::from_millis(40);
const SETTLED: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Place {
    on: RefCell<Option<gdk::Monitor>>,
    away: Cell<bool>,
    round: Cell<u32>,
}

fn screens() -> Option<gio::ListModel> {
    gdk::Display::default().map(|display| display.monitors())
}

fn first(screens: &gio::ListModel) -> Option<gdk::Monitor> {
    screens.item(0).and_downcast()
}

fn listed(screens: &gio::ListModel, screen: &gdk::Monitor) -> bool {
    let mut all = screens.iter::<gdk::Monitor>().flatten();
    all.any(|each| each == *screen)
}

pub fn stay(window: &impl IsA<gtk::Window>) {
    window.as_ref().add_css_class(STAYS);
}

pub(super) fn watch(window: &gtk::Window) {
    let Some(screens) = screens() else {
        return;
    };
    let place: Rc<Place> = Rc::default();
    let (entered, ended) = (place.clone(), place.clone());
    window.connect_realize(move |window| {
        let entered = entered.clone();
        if let Some(surface) = window.surface() {
            surface.connect_enter_monitor(move |_, screen| {
                entered.on.replace(Some(screen.clone()));
                entered.away.set(false);
            });
        }
    });
    let weak = window.downgrade();
    let id = screens.connect_items_changed(move |screens, _, _, _| {
        let window = weak.upgrade();
        let window = window.filter(|window| window.is_mapped() || place.away.get());
        let Some(window) = window else {
            return;
        };
        let stays = window.has_css_class(STAYS);
        let known = place.on.borrow().clone();
        let gone = known.map(|screen| !listed(screens, &screen));
        if !gone.unwrap_or(stays) {
            return;
        }
        place.on.take();
        if stays {
            settle(&window, &place, first(screens));
        } else {
            leave(&window);
        }
    });
    let id = RefCell::new(Some(id));
    window.connect_destroy(move |_| {
        ended.round.set(ended.round.get() + 1);
        if let Some(id) = id.take() {
            screens.disconnect(id);
        }
    });
}

fn settle(window: &gtk::Window, place: &Rc<Place>, screen: Option<gdk::Monitor>) {
    let round = place.round.get() + 1;
    place.round.set(round);
    place.away.set(true);
    window.set_visible(false);
    let Some(screen) = screen else {
        return;
    };
    if window.monitor().is_some() {
        window.set_monitor(&screen);
    }
    window.present();
    let (weak, place) = (window.downgrade(), place.clone());
    glib::spawn_future_local(async move {
        for _ in 0..TRIES {
            glib::timeout_future(SETTLED).await;
            let still = || weak.upgrade().filter(|_| place.round.get() == round);
            match still() {
                Some(window) if window.is_mapped() && !window.is_active() => {
                    window.set_visible(false);
                }
                _ => return,
            }
            place.away.set(true);
            keys_back().await;
            let Some(window) = still() else {
                return;
            };
            window.present();
        }
    });
}

fn leave(window: &gtk::Window) {
    let hold = window.application().map(|app| app.hold());
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_visible(false);
    let window = window.clone();
    glib::spawn_future_local(async move {
        keys_back().await;
        window.close();
        window.destroy();
        drop(hold);
    });
}

async fn keys_back() {
    if let Ok(Err(error)) = gio::spawn_blocking(hand_back).await {
        log::warn(format_args!("no window has the keyboard back: {error}"));
    }
}

fn hand_back() -> Fallible<()> {
    let mut sway = Sway::connect()?;
    for _ in 0..TRIES {
        let tree = sway.tree()?;
        if focused(&tree) {
            return Ok(());
        }
        if let Some(command) = aim(&tree) {
            sway.run(&command)?;
        }
        std::thread::sleep(SOON);
    }
    Ok(())
}

fn below(node: &Node) -> impl Iterator<Item = &Node> {
    node.nodes.iter().chain(&node.floating_nodes)
}

fn focused(node: &Node) -> bool {
    node.focused || below(node).any(focused)
}

fn next(node: &Node) -> Option<&Node> {
    let child = |id: &i64| below(node).find(|child| child.id == *id);
    node.focus.iter().find_map(child)
}

fn aim(tree: &Node) -> Option<String> {
    let screen = next(tree)?;
    let mut end = screen;
    while let Some(child) = next(end) {
        end = child;
    }
    match end.node_type {
        NodeType::Con | NodeType::FloatingCon => Some(format!("[con_id={}] focus", end.id)),
        _ => Some(format!("focus output \"{}\"", screen.name.as_deref()?)),
    }
}
