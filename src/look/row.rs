mod plain;

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk4 as gtk;

use super::caption;
use crate::log;

trait Control {
    fn set(&self, value: &str) -> Option<String>;
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Row {
        pub(super) state: OnceCell<super::State>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "SolanumRow";
        type Type = super::Row;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for Row {}

    impl WidgetImpl for Row {}
    impl ListBoxRowImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

struct State {
    control: Rc<dyn Control>,
    name: gtk::Label,
    help: gtk::Label,
    value: RefCell<String>,
}

impl Row {
    fn build<C: Control + 'static>(
        label: &str,
        class: &str,
        value: String,
        control: C,
        widgets: &[&gtk::Widget],
    ) -> Row {
        let row: Row = glib::Object::new();
        row.add_css_class(class);
        row.update_property(&[gtk::accessible::Property::Label(label)]);
        let (name, help) = (caption(label, "label"), caption("", "help"));
        help.set_visible(false);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.append(&name);
        text.append(&help);
        let right = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        right.add_css_class("control");
        right.set_valign(gtk::Align::Center);
        for widget in widgets {
            right.append(*widget);
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        line.append(&text);
        line.append(&right);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 16);
        column.append(&line);
        row.set_child(Some(&column));
        let state = State {
            control: Rc::new(control),
            name,
            help,
            value: RefCell::new(value),
        };
        let _ = row.imp().state.set(state);
        row
    }

    fn state(&self) -> &State {
        self.imp()
            .state
            .get()
            .expect("a row is made by one of its kinds")
    }

    pub fn help(self, text: &str) -> Row {
        let help = &self.state().help;
        help.set_text(text);
        help.set_visible(!text.is_empty());
        self
    }

    pub fn label(&self) -> String {
        self.state().name.text().to_string()
    }

    pub fn value(&self) -> String {
        self.state().value.borrow().clone()
    }

    pub fn set(&self, value: &str) {
        let stored = self.state().control.set(value);
        match stored {
            Some(stored) => {
                self.state().value.replace(stored);
            }
            None => log::warn(format_args!(
                "{} keeps {:?}: that isn't a value it takes",
                self.label(),
                self.value()
            )),
        }
    }
}
