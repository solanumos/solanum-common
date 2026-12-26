use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::password::Password;
use super::room::grown;
use super::{Weakly, caption, enters, press, spaces};
use crate::words::t;

const WIDE: i32 = 400;
const EDGES: i32 = 32;
const INSIDE: i32 = 48;
const MANY: usize = 4;

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Option<usize>)>>>>;

struct Answers<'a> {
    words: &'a [&'a str],
    leave: &'a str,
    main: bool,
    safe: bool,
}

fn parts(text: &str) -> (&str, &str) {
    let end = text
        .find('\n')
        .or_else(|| text.find("? ").map(|at| at + 1))
        .unwrap_or(text.len());
    let (question, rest) = text.split_at(end);
    let rest = rest.trim();
    let rest = match rest.contains(". ") {
        true => rest,
        false => rest.trim_end_matches('.'),
    };
    (question.trim_end_matches('.'), rest)
}

fn words(text: &str, class: &str) -> gtk::Label {
    let label = caption(text, class);
    label.set_max_width_chars(1);
    label
}

fn asks(window: &gtk::Window) -> Option<gtk::Window> {
    let parent = window.transient_for()?;
    let asking = window.has_css_class("dialog") && window.is_modal();
    (asking && !parent.has_css_class("layer")).then_some(parent)
}

fn hush(window: &gtk::Window) {
    if let Some(parent) = asks(window) {
        parent.add_css_class("quiet");
    }
}

fn speak(window: &gtk::Window) {
    let Some(parent) = asks(window) else {
        return;
    };
    let others = gtk::Window::list_toplevels().into_iter();
    let others = others.filter_map(|other| other.downcast::<gtk::Window>().ok());
    let mut others = others.filter(|other| other != window && other.is_mapped());
    if !others.any(|other| asks(&other).as_ref() == Some(&parent)) {
        parent.remove_css_class("quiet");
    }
}

pub(super) fn listen() {
    let windows = gtk::Window::toplevels();
    windows.connect_items_changed(|windows, at, _, added| {
        for at in at..at + added {
            if let Some(window) = windows.item(at).and_downcast::<gtk::Window>() {
                window.connect_map(hush);
                window.connect_unmap(speak);
                super::held::listen(&window);
            }
        }
    });
}

fn wide(parent: &gtk::Window) -> i32 {
    let (usual, room) = (grown(parent, WIDE), parent.width() - EDGES);
    if room > 0 { usual.min(room) } else { usual }
}

fn listed(answers: &[gtk::Button], buttons: &gtk::Box) -> gtk::Box {
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    rows.add_css_class("answers");
    for button in answers {
        if let Some(word) = button.first_child().and_downcast::<gtk::Label>() {
            word.set_xalign(0.0);
            word.set_wrap(true);
            word.set_max_width_chars(1);
        }
        buttons.remove(button);
        rows.append(button);
    }
    rows
}

fn around(window: &gtk::Window, first: &gtk::Button, back: &gtk::Button) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (first, back) = (first.downgrade(), back.downgrade());
    keys.connect_key_pressed(move |_, key, _, _| {
        let ends = first.upgrade().zip(back.upgrade());
        glib::Propagation::from(ends.is_some_and(|(first, back)| match key {
            gdk::Key::Down | gdk::Key::KP_Down if back.is_focus() => first.grab_focus(),
            gdk::Key::Up | gdk::Key::KP_Up if first.is_focus() => back.grab_focus(),
            _ => false,
        }))
    });
    window.add_controller(keys);
}

fn follow(parent: &gtk::Window, window: &gtk::Window) {
    let weak = window.downgrade();
    let id = parent.connect_unrealize(move |parent| {
        if !gtk::Window::list_toplevels().contains(parent.upcast_ref()) {
            weak.with(|window| {
                window.close();
                window.destroy();
            });
        }
    });
    let (parent, id) = (parent.downgrade(), RefCell::new(Some(id)));
    window.connect_unrealize(move |_| {
        if let (Some(parent), Some(id)) = (parent.upgrade(), id.take()) {
            parent.disconnect(id);
        }
    });
}

fn ahead(keys: &gtk::EventControllerKey, window: &gtk::Window) -> bool {
    let surface = keys.current_event().and_then(|event| event.surface());
    let native = surface.and_then(|surface| gtk::Native::for_surface(&surface));
    let root = native.and_then(|native| native.root());
    root.is_some_and(|root| root.upcast_ref::<gtk::Widget>() != window)
}

fn answer(done: &Done, window: &gtk::Window, at: Option<usize>) {
    let done = done.take();
    if let Some(done) = done {
        done(at);
    }
    window.close();
}

fn ask(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    field: Option<&gtk::Widget>,
    answers: Answers,
    done: impl FnOnce(Option<usize>) + 'static,
) {
    let window: gtk::Window = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Dialog)
        .property("transient-for", parent.as_ref())
        .property("modal", true)
        .property("resizable", false)
        .property("title", text.replace('\n', " "))
        .build();
    window.add_css_class("dialog");
    super::layer::above(parent.as_ref(), &window);
    follow(parent.as_ref(), &window);
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let (question, rest) = parts(text);
    let wide = wide(parent.as_ref());
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.set_size_request(wide, -1);
    column.append(&words(question, "question"));
    if !rest.is_empty() {
        column.append(&words(rest, "rest"));
    }
    if let Some(field) = field {
        field.add_css_class("field");
        column.append(field);
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    buttons.add_css_class("buttons");
    buttons.set_halign(gtk::Align::End);
    let made = |word: &str, at: Option<usize>| {
        let button = gtk::Button::with_label(word);
        let (done, window) = (done.clone(), window.downgrade());
        button.connect_clicked(move |_| window.with(|window| answer(&done, &window, at)));
        buttons.append(&button);
        button
    };
    let back = match answers.leave {
        "" => made(&t("Go back", &[]), None),
        leave => made(leave, None),
    };
    let words = answers.words.iter().enumerate();
    let given: Vec<gtk::Button> = words.map(|(at, word)| made(word, Some(at))).collect();
    let last = given.last().unwrap_or(&back);
    if answers.main {
        last.add_css_class("main");
    }
    column.append(&buttons);
    window.set_child(Some(&column));
    let needed = buttons.measure(gtk::Orientation::Horizontal, -1).1;
    if answers.words.len() >= MANY || needed > wide - INSIDE {
        let rows = listed(&given, &buttons);
        column.insert_child_after(&rows, buttons.prev_sibling().as_ref());
        if let Some(first) = given.first() {
            around(&window, first, &back);
        }
    }
    let typed = field.and_then(|field| field.dynamic_cast_ref::<gtk::Editable>());
    let typed = typed.map(EditableExt::text);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (answered, weak) = (done.clone(), window.downgrade());
    keys.connect_key_pressed(move |keys, key, _, _| {
        glib::Propagation::from(weak.with(|window| {
            let early = ahead(keys, &window);
            let focus = gtk::prelude::RootExt::focus(&window);
            let field = focus.as_ref().and_then(|focus| focus.dynamic_cast_ref());
            let at = match (key, field) {
                (gdk::Key::Escape, _) => None,
                (key, Some(field)) if enters(key) => {
                    if early && Some(gtk::Editable::text(field)) == typed {
                        return true;
                    }
                    Some(0)
                }
                (_, Some(_)) => return early && focus.is_some_and(|focus| keys.forward(&focus)),
                (key, None) if enters(key) || spaces(key) => {
                    let button = focus.filter(|focus| focus.is::<gtk::Button>());
                    return early || button.is_some_and(|button| press(&button));
                }
                _ => return false,
            };
            answer(&answered, &window, at);
            true
        }))
    });
    window.add_controller(keys);
    window.connect_close_request(move |_| {
        if let Some(done) = done.take() {
            done(None);
        }
        glib::Propagation::Proceed
    });
    window.present();
    match field {
        Some(field) => field.grab_focus(),
        None if answers.safe => back.grab_focus(),
        None => last.grab_focus(),
    };
}

pub fn choose(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answers: &[&str],
    answered: impl FnOnce(Option<usize>) + 'static,
) {
    choose_or(parent, text, answers, "", answered);
}

pub fn choose_or(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answers: &[&str],
    leave: &str,
    answered: impl FnOnce(Option<usize>) + 'static,
) {
    let answers = Answers {
        words: answers,
        leave,
        main: false,
        safe: true,
    };
    ask(parent, text, None, answers, answered);
}

pub fn confirm(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answer: &str,
    answered: impl FnOnce(bool) + 'static,
) {
    let answers = Answers {
        words: &[answer],
        leave: "",
        main: true,
        safe: false,
    };
    ask(parent, text, None, answers, |at| answered(at.is_some()));
}

pub fn input(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    value: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    input_as(parent, text, value, &t("Go on", &[]), answered);
}

pub fn input_as(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    value: &str,
    answer: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    input_or(parent, text, value, [answer, ""], answered);
}

pub fn input_or(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    value: &str,
    [answer, leave]: [&str; 2],
    answered: impl FnOnce(Option<String>) + 'static,
) {
    let entry = gtk::Entry::builder().text(value).build();
    entry.update_property(&[gtk::accessible::Property::Label(text)]);
    let field = entry.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| field.text().to_string()));
    let answers = Answers {
        words: &[answer],
        leave,
        main: true,
        safe: true,
    };
    ask(parent, text, Some(entry.upcast_ref()), answers, done);
}

pub fn password(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    password_as(parent, text, &t("Go on", &[]), answered);
}

pub fn password_as(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answer: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    let field = Password::new(text);
    let typed = field.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| typed.text()));
    let answers = Answers {
        words: &[answer],
        leave: "",
        main: true,
        safe: true,
    };
    ask(parent, text, Some(field.widget()), answers, done);
}
