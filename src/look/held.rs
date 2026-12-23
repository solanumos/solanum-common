use std::cell::Cell;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Weakly, enters, spaces};

type Pressed = Option<(gdk::Key, u32)>;

thread_local! {
    static HELD: Cell<Pressed> = const { Cell::new(None) };
}

pub(super) fn typing(focus: Option<&gtk::Widget>) -> bool {
    focus.is_some_and(|focus| focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>())
}

fn acts(key: gdk::Key, focus: Option<&gtk::Widget>) -> bool {
    let writing = focus.is_some_and(|focus| focus.is::<gtk::TextView>());
    (enters(key) && !writing) || (spaces(key) && !typing(focus))
}

pub(super) fn listen(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, code, _| {
        let pressed = Some((key, code));
        let again = HELD.replace(pressed) == pressed;
        let focus = || weak.with(|window| gtk::prelude::GtkWindowExt::focus(&window));
        glib::Propagation::from(again && acts(key, focus().as_ref()))
    });
    keys.connect_key_released(|_, _, code, _| {
        if HELD.get().is_some_and(|(_, held)| held == code) {
            HELD.set(None);
        }
    });
    window.add_controller(keys.clone());
    window.connect_map(move |window| {
        window.remove_controller(&keys);
        window.add_controller(keys.clone());
    });
    window.connect_is_active_notify(|_| HELD.set(None));
}
