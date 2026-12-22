use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Weakly, caption};
use crate::words::t;

const WIDEST: i32 = 56;
const MANY: usize = 3;

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Option<usize>)>>>>;

struct Answers<'a> {
    words: &'a [&'a str],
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
    label.set_max_width_chars(WIDEST);
    label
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
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let (question, rest) = parts(text);
    let said = gtk::Box::new(gtk::Orientation::Vertical, 8);
    said.append(&words(question, "question"));
    if !rest.is_empty() {
        said.append(&words(rest, "answer"));
    }
    let column = gtk::Box::new(gtk::Orientation::Vertical, 16);
    column.append(&said);
    if let Some(field) = field {
        column.append(field);
    }
    let many = answers.words.len() > MANY;
    let (lined, side) = match many {
        true => (gtk::Orientation::Vertical, gtk::Align::Fill),
        false => (gtk::Orientation::Horizontal, gtk::Align::End),
    };
    let buttons = gtk::Box::new(lined, 8);
    buttons.set_halign(side);
    let back = t("Go back", &[]);
    for (at, word) in std::iter::once(back.as_str())
        .chain(answers.words.iter().copied())
        .enumerate()
    {
        let button = gtk::Button::with_label(word);
        if answers.main && at == answers.words.len() {
            button.add_css_class("main");
        }
        let (done, window) = (done.clone(), window.downgrade());
        button.connect_clicked(move |_| {
            window.with(|window| answer(&done, &window, at.checked_sub(1)))
        });
        buttons.append(&button);
    }
    column.append(&buttons);
    window.set_child(Some(&column));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (answered, weak) = (done.clone(), window.downgrade());
    keys.connect_key_pressed(move |_, key, _, _| {
        glib::Propagation::from(weak.with(|window| {
            let focus = gtk::prelude::RootExt::focus(&window);
            let typing = focus.is_some_and(|focus| focus.is::<gtk::Editable>());
            let at = match key {
                gdk::Key::Escape => None,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter if typing => Some(0),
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
    let goal = match answers.safe {
        true => buttons.first_child(),
        false => buttons.last_child(),
    };
    match field {
        Some(field) => field.grab_focus(),
        None => goal.is_some_and(|button| button.grab_focus()),
    };
}

pub fn choose(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answers: &[&str],
    answered: impl FnOnce(Option<usize>) + 'static,
) {
    let answers = Answers {
        words: answers,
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
    let entry = gtk::Entry::builder().text(value).build();
    entry.update_property(&[gtk::accessible::Property::Label(text)]);
    let field = entry.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| field.text().to_string()));
    let answers = Answers {
        words: &[answer],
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
    let entry = gtk::PasswordEntry::builder().show_peek_icon(true).build();
    entry.update_property(&[gtk::accessible::Property::Label(text)]);
    let field = entry.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| field.text().to_string()));
    let answers = Answers {
        words: &[answer],
        main: true,
        safe: true,
    };
    ask(parent, text, Some(entry.upcast_ref()), answers, done);
}
