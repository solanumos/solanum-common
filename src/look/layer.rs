use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;
use gtk4_layer_shell::{KeyboardMode, LayerShell};

use crate::sway::Sway;

const NUDGE: &str = "gaps inner current plus 0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Panel(Edge),
    Dock(Edge),
    Overlay,
    Background,
}

const ALL: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];

impl Edge {
    fn side(self) -> gtk4_layer_shell::Edge {
        match self {
            Edge::Top => gtk4_layer_shell::Edge::Top,
            Edge::Bottom => gtk4_layer_shell::Edge::Bottom,
            Edge::Left => gtk4_layer_shell::Edge::Left,
            Edge::Right => gtk4_layer_shell::Edge::Right,
        }
    }

    fn across(self) -> [Edge; 2] {
        match self {
            Edge::Top | Edge::Bottom => [Edge::Left, Edge::Right],
            Edge::Left | Edge::Right => [Edge::Top, Edge::Bottom],
        }
    }

    fn word(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Bottom => "bottom",
            Edge::Left => "left",
            Edge::Right => "right",
        }
    }
}

pub fn layer(window: &impl IsA<gtk::Window>, kind: Layer, monitor: Option<&gdk::Monitor>) {
    use gtk4_layer_shell::Layer as Level;
    let window = window.as_ref();
    window.init_layer_shell();
    window.set_namespace(&format!("solanum-{}", super::name()));
    if let Some(monitor) = monitor {
        window.set_monitor(monitor);
    }
    window.add_css_class("layer");
    let (level, anchors, keys, class) = match kind {
        Layer::Panel(edge) => {
            let [one, other] = edge.across();
            let anchors = vec![edge, one, other];
            (Level::Top, anchors, KeyboardMode::OnDemand, "panel")
        }
        Layer::Dock(edge) => (Level::Top, vec![edge], KeyboardMode::None, "dock"),
        Layer::Overlay => (
            Level::Overlay,
            ALL.to_vec(),
            KeyboardMode::Exclusive,
            "overlay",
        ),
        Layer::Background => (
            Level::Background,
            ALL.to_vec(),
            KeyboardMode::None,
            "background",
        ),
    };
    window.set_layer(level);
    for edge in anchors {
        window.set_anchor(edge.side(), true);
    }
    window.set_keyboard_mode(keys);
    window.add_css_class(class);
    nudge(window);
    match kind {
        Layer::Panel(edge) => {
            window.auto_exclusive_zone_enable();
            window.add_css_class(edge.word());
        }
        Layer::Dock(edge) => {
            window.set_exclusive_zone(0);
            window.add_css_class(edge.word());
        }
        Layer::Overlay | Layer::Background => window.set_exclusive_zone(-1),
    }
    if kind == Layer::Overlay {
        super::screen::watch(window);
    }
}

pub fn reserve(window: &impl IsA<gtk::Window>, room: bool) {
    if room {
        window.auto_exclusive_zone_enable();
    } else {
        window.set_exclusive_zone(0);
    }
}

pub(super) fn above(parent: &gtk::Window, window: &gtk::Window) {
    use gtk4_layer_shell::Layer as Level;
    if !parent.is_layer_window() {
        return;
    }
    window.init_layer_shell();
    window.add_css_class("layer");
    window.set_namespace(&format!("solanum-{}", super::name()));
    let level = parent.layer();
    window.set_layer(if level == Level::Overlay {
        Level::Overlay
    } else {
        Level::Top
    });
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    nudge(window);
    super::screen::watch(window);
    let shown = parent
        .surface()
        .and_then(|surface| surface.display().monitor_at_surface(&surface));
    if let Some(monitor) = parent.monitor().or(shown) {
        window.set_monitor(&monitor);
    }
}

fn nudge(window: &gtk::Window) {
    let waiting: Rc<RefCell<Option<gtk::TickCallbackId>>> = Rc::default();
    let pending = waiting.clone();
    window.connect_map(move |window| {
        let frames = Cell::new(0);
        let tick = window.add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 2 {
                return glib::ControlFlow::Continue;
            }
            std::thread::spawn(|| {
                if let Ok(mut sway) = Sway::connect() {
                    let _ = sway.run(NUDGE);
                }
            });
            glib::ControlFlow::Break
        });
        if let Some(old) = pending.replace(Some(tick)) {
            old.remove();
        }
    });
    window.connect_unmap(move |_| {
        if let Some(tick) = waiting.take() {
            tick.remove();
        }
    });
}
