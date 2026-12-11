use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::{Weakly, caption};
use crate::words::t;

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Option<usize>)>>>>;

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
    answers: &[&str],
    done: impl FnOnce(Option<usize>) + 'static,
) {
    let window: gtk::Window = glib::Object::builder()
        .property("accessible-role", gtk::AccessibleRole::Dialog)
        .property("transient-for", parent.as_ref())
        .property("modal", true)
        .property("resizable", false)
        .property("title", text)
        .build();
    window.add_css_class("dialog");
    super::layer::above(parent.as_ref(), &window);
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let question = caption(text, "question");
    question.set_max_width_chars(48);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 16);
    column.append(&question);
    if let Some(field) = field {
        column.append(field);
    }
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let back = t("Go back", &[]);
    for (at, word) in std::iter::once(back.as_str())
        .chain(answers.iter().copied())
        .enumerate()
    {
        let button = gtk::Button::with_label(word);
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
    match field {
        Some(field) => field.grab_focus(),
        None => buttons
            .first_child()
            .is_some_and(|button| button.grab_focus()),
    };
}

pub fn choose(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answers: &[&str],
    answered: impl FnOnce(Option<usize>) + 'static,
) {
    ask(parent, text, None, answers, answered);
}

pub fn input(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    value: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    let entry = gtk::Entry::builder().text(value).build();
    entry.update_property(&[gtk::accessible::Property::Label(text)]);
    let field = entry.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| field.text().to_string()));
    ask(
        parent,
        text,
        Some(entry.upcast_ref()),
        &[&t("OK", &[])],
        done,
    );
}

pub fn password(
    parent: &impl IsA<gtk::Window>,
    text: &str,
    answered: impl FnOnce(Option<String>) + 'static,
) {
    let entry = gtk::PasswordEntry::builder().show_peek_icon(true).build();
    entry.update_property(&[gtk::accessible::Property::Label(text)]);
    let field = entry.clone();
    let done = move |at: Option<usize>| answered(at.map(|_| field.text().to_string()));
    ask(
        parent,
        text,
        Some(entry.upcast_ref()),
        &[&t("OK", &[])],
        done,
    );
}
