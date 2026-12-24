use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Weakly, enters, spaces};

const QUICK: u32 = 100;

#[derive(Clone, Copy)]
struct Moment {
    at: u32,
    ours: bool,
}

#[derive(Clone, Copy)]
struct Key {
    named: (gdk::Key, u32),
    when: Moment,
    down: bool,
}

struct Click {
    window: glib::WeakRef<gtk::Window>,
    place: (f64, f64),
    when: Moment,
    down: bool,
    rest: bool,
}

thread_local! {
    static KEY: Cell<Option<Key>> = const { Cell::new(None) };
    static CLICK: RefCell<Option<Click>> = const { RefCell::new(None) };
    static KEY_SPENT: Cell<bool> = const { Cell::new(false) };
    static CLICK_SPENT: Cell<bool> = const { Cell::new(false) };
}

impl Moment {
    fn of(stamp: u32) -> Moment {
        let ours = stamp == 0;
        let at = match ours {
            true => (glib::monotonic_time() / 1000) as u32,
            false => stamp,
        };
        Moment { at, ours }
    }

    fn soon_after(self, before: Moment, window: &gtk::Window) -> bool {
        let most = match self.ours || before.ours {
            true => QUICK,
            false => window.settings().gtk_double_click_time().max(0) as u32,
        };
        self.at.wrapping_sub(before.at) <= most
    }
}

pub(super) fn typing(focus: Option<&gtk::Widget>) -> bool {
    focus.is_some_and(|focus| focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>())
}

fn acts(key: gdk::Key, focus: Option<&gtk::Widget>) -> bool {
    let writing = focus.is_some_and(|focus| focus.is::<gtk::TextView>());
    (enters(key) && !writing) || (spaces(key) && !typing(focus))
}

pub fn spent() {
    KEY_SPENT.set(true);
    CLICK_SPENT.set(true);
    let held = CLICK.with_borrow_mut(|click| {
        let click = click.as_mut().filter(|click| click.down)?;
        click.down = false;
        click.rest = true;
        click.window.upgrade()
    });
    if let Some(window) = held {
        let_go(window.upcast_ref());
    }
}

fn let_go(widget: &gtk::Widget) {
    let all = widget.observe_controllers();
    let gestures = (0..all.n_items()).filter_map(|at| all.item(at).and_downcast::<gtk::Gesture>());
    let active: Vec<gtk::Gesture> = gestures.filter(|gesture| gesture.is_active()).collect();
    active.iter().for_each(|gesture| gesture.reset());
    let mut child = widget.first_child();
    while let Some(each) = child {
        if each.state_flags().contains(gtk::StateFlags::ACTIVE) {
            let_go(&each);
        }
        child = each.next_sibling();
    }
}

fn pressed(window: &gtk::Window, event: &gdk::Event) -> bool {
    let when = Moment::of(event.time());
    let place = event.position().unwrap_or_default();
    let far = f64::from(window.settings().gtk_double_click_distance());
    let near =
        |other: (f64, f64)| (place.0 - other.0).abs() <= far && (place.1 - other.1).abs() <= far;
    let rest = CLICK_SPENT.get()
        && CLICK.with_borrow(|before| {
            before.as_ref().is_some_and(|before| {
                let here = before.window.upgrade().as_ref() == Some(window);
                when.soon_after(before.when, window) && (!here || near(before.place))
            })
        });
    CLICK_SPENT.set(rest);
    let click = Click {
        window: window.downgrade(),
        place,
        when,
        down: !rest,
        rest,
    };
    CLICK.replace(Some(click));
    rest
}

fn released() -> bool {
    CLICK.with_borrow_mut(|click| {
        click.as_mut().is_some_and(|click| {
            click.down = false;
            click.rest
        })
    })
}

fn clicks(window: &gtk::Window) -> gtk::EventController {
    let clicks = gtk::EventControllerLegacy::new();
    let weak = window.downgrade();
    clicks.connect_event(move |_, event| {
        use gdk::EventType::{ButtonPress, ButtonRelease, TouchBegin, TouchCancel, TouchEnd};
        glib::Propagation::from(match event.event_type() {
            ButtonPress | TouchBegin => weak.with(|window| pressed(&window, event)),
            ButtonRelease | TouchEnd | TouchCancel => released(),
            _ => false,
        })
    });
    clicks.upcast()
}

fn keys(window: &gtk::Window) -> gtk::EventController {
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |keys, key, code, _| {
        let when = Moment::of(keys.current_event_time());
        let named = (key, code);
        let before = KEY.replace(Some(Key {
            named,
            when,
            down: true,
        }));
        let before = before.filter(|before| before.named == named);
        glib::Propagation::from(weak.with(|window| {
            let rest = before.is_some_and(|before| {
                before.down || (KEY_SPENT.get() && when.soon_after(before.when, &window))
            });
            if !rest {
                KEY_SPENT.set(false);
            }
            rest && acts(key, gtk::prelude::GtkWindowExt::focus(&window).as_ref())
        }))
    });
    keys.connect_key_released(|_, _, code, _| {
        if let Some(key) = KEY.get().filter(|key| key.named.1 == code) {
            KEY.set(Some(Key { down: false, ..key }));
        }
    });
    keys.upcast()
}

pub(super) fn listen(window: &gtk::Window) {
    let first = [keys(window), clicks(window)];
    for each in &first {
        each.set_propagation_phase(gtk::PropagationPhase::Capture);
        window.add_controller(each.clone());
    }
    window.connect_map(move |window| {
        for each in &first {
            window.remove_controller(each);
            window.add_controller(each.clone());
        }
        spent();
    });
    window.connect_is_active_notify(|_| {
        if let Some(key) = KEY.get() {
            KEY.set(Some(Key { down: false, ..key }));
        }
    });
}
