mod arrange;
mod choice;
mod entry;
mod line;
mod plain;
mod slider;
mod title;
mod toggle;

use std::any::Any;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::frame::{Page, Place, Query, WeakPage};
use super::marks::{Mark, told};
use super::{Heard, Hint, Weakly, caption, put, said};
use crate::log;
use crate::status::Status;
use crate::words::t;

const WIDEST: i32 = 72;
const SENTENCE: i32 = 560;
const BESIDE: i32 = 448;
const BELOW: i32 = 14;

type Marked = Rc<dyn Fn(bool)>;

trait Control {
    fn set(&self, value: &str) -> Option<String>;

    fn hints(&self, editing: bool) -> Vec<Hint>;

    fn activate(&self, _row: &Row) {}

    fn key(&self, _row: &Row, _key: gdk::Key, _shift: bool) -> bool {
        false
    }

    fn spoken(&self, value: &str) -> String {
        value.to_string()
    }

    fn unit(&self, _unit: &str) {}

    fn told(&self) -> String {
        String::new()
    }

    fn sentence(&self) -> i32 {
        SENTENCE
    }

    fn folds(&self) -> bool {
        false
    }

    fn dress(&self) {}

    fn slim(&self, _row: &Row, _text: &gtk::Widget) {}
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

    impl ObjectImpl for Row {
        fn dispose(&self) {
            if let Some(state) = self.state.get() {
                state.changed.take();
                state.marked.take();
            }
        }
    }

    impl WidgetImpl for Row {}
    impl ListBoxRowImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

struct Says {
    line: gtk::Box,
    mark: Mark,
    words: gtk::Label,
}

impl Says {
    fn under(help: &gtk::Label) -> Says {
        let mark = Mark::new(Status::NotRun);
        mark.widget().set_valign(gtk::Align::Start);
        mark.widget()
            .update_state(&[gtk::accessible::State::Hidden(true)]);
        let words = caption("", "help");
        words.set_hexpand(true);
        words.set_max_width_chars(1);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.add_css_class("says");
        line.append(mark.widget());
        line.append(&words);
        if let Some(text) = help.parent().and_downcast::<gtk::Box>() {
            text.insert_child_after(&line, Some(help));
        }
        Says { line, mark, words }
    }

    fn told(&self) -> Option<String> {
        let words = || format!("{}. {}", told(self.mark.status()), self.words.text());
        self.line.get_visible().then(words)
    }
}

struct State {
    control: Rc<dyn Control>,
    kind: Rc<dyn Any>,
    name: gtk::Label,
    tag: gtk::Label,
    whose: gtk::Label,
    beside: gtk::Label,
    help: gtk::Label,
    says: OnceCell<Says>,
    mark: Mark,
    found: OnceCell<Mark>,
    status: Cell<Option<Status>>,
    value: RefCell<String>,
    changed: RefCell<Option<Heard>>,
    words: RefCell<String>,
    place: RefCell<Place>,
    heads: Cell<bool>,
    dressed: Cell<bool>,
    page: RefCell<WeakPage>,
    check: OnceCell<gtk::CheckButton>,
    marked: RefCell<Option<Marked>>,
    quiet: Cell<bool>,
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
        let mark = Mark::new(Status::NotRun);
        mark.widget().set_visible(false);
        mark.widget().set_valign(gtk::Align::Center);
        mark.widget()
            .update_state(&[gtk::accessible::State::Hidden(true)]);
        let (name, help) = (caption(label, "label"), caption("", "help"));
        help.set_visible(false);
        help.set_max_width_chars(WIDEST);
        help.set_halign(gtk::Align::Start);
        let [tag, whose] = [(); 2].map(|()| caption("", "word"));
        for word in [&tag, &whose] {
            word.set_wrap(false);
            word.set_visible(false);
        }
        whose.add_css_class("whose");
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title.append(&name);
        title.append(mark.widget());
        title.append(&tag);
        title.append(&whose);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.append(&title);
        text.append(&help);
        let right = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        right.add_css_class("control");
        right.set_valign(gtk::Align::Center);
        let beside = caption("", "detail");
        beside.set_valign(gtk::Align::Center);
        beside.set_visible(false);
        right.append(&beside);
        for widget in widgets {
            right.append(*widget);
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        line.append(&text);
        line.append(&right);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 16);
        column.append(&line);
        row.set_child(Some(&column));
        let control = Rc::new(control);
        let state = State {
            control: control.clone(),
            kind: control,
            name,
            tag,
            whose,
            beside,
            help,
            says: OnceCell::new(),
            mark,
            found: OnceCell::new(),
            status: Cell::new(None),
            value: RefCell::new(value),
            changed: RefCell::default(),
            words: RefCell::new(label.to_lowercase()),
            place: RefCell::default(),
            heads: Cell::new(false),
            dressed: Cell::new(false),
            page: RefCell::default(),
            check: OnceCell::new(),
            marked: RefCell::default(),
            quiet: Cell::new(false),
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

    fn with<C: 'static>(&self, act: impl FnOnce(&C)) {
        if let Some(control) = self.state().kind.downcast_ref::<C>() {
            act(control);
        }
    }

    fn labels(&self, widget: &impl IsA<gtk::Accessible>) {
        widget.update_relation(&[gtk::accessible::Relation::LabelledBy(&[self
            .state()
            .name
            .upcast_ref()])]);
    }

    fn hold(&self, popover: &impl IsA<gtk::Popover>) {
        let weak = self.downgrade();
        popover.connect_closed(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || weak.with(|row| row.back()));
        });
    }

    fn back(&self) {
        let focus = self.root().and_then(|root| root.focus());
        if focus.is_none_or(|focus| focus.is_ancestor(self)) {
            self.grab_focus();
        }
    }

    fn below(&self, widget: &impl IsA<gtk::Widget>) {
        if let Some(column) = self.child().and_downcast::<gtk::Box>() {
            column.append(widget);
        }
    }

    pub fn help(self, text: &str) -> Row {
        let help = &self.state().help;
        put(help, text);
        help.set_visible(!text.is_empty());
        self.describe();
        self
    }

    pub fn says(&self, line: Option<(Status, &str)>) {
        let state = self.state();
        if let Some((status, words)) = line {
            let says = state.says.get_or_init(|| Says::under(&state.help));
            says.mark.set(status);
            put(&says.words, words);
        }
        if let Some(says) = state.says.get() {
            says.line.set_visible(line.is_some());
            self.describe();
        }
    }

    pub fn tag(self, word: &str) -> Row {
        let tag = &self.state().tag;
        tag.set_text(word);
        tag.set_visible(!word.is_empty());
        self.describe();
        self
    }

    pub fn beside(&self, value: &str) {
        let beside = &self.state().beside;
        beside.set_text(value);
        beside.set_visible(!value.is_empty());
        self.describe();
    }

    pub fn whose(self, word: &str) -> Row {
        let whose = &self.state().whose;
        whose.set_text(word);
        whose.set_visible(!word.is_empty());
        self.describe();
        self
    }

    pub fn keywords(self, words: &[&str]) -> Row {
        let mut all = self.label().to_lowercase();
        for word in words {
            all.push(' ');
            all.push_str(&word.to_lowercase());
        }
        self.state().words.replace(all);
        self
    }

    pub fn unit(self, unit: &str) -> Row {
        self.state().control.unit(unit);
        self
    }

    pub fn on_change(self, changed: impl Fn(&str) + 'static) -> Row {
        self.state().changed.replace(Some(Rc::new(changed)));
        self
    }

    pub fn markable(self, marked: impl Fn(bool) + 'static) -> Row {
        self.state().marked.replace(Some(Rc::new(marked)));
        if self.state().check.get().is_some() {
            return self;
        }
        let check = gtk::CheckButton::builder().focusable(false).build();
        self.labels(&check);
        let weak = self.downgrade();
        check.connect_toggled(move |check| weak.with(|row| row.flipped(check.is_active())));
        let line = self.child().and_then(|column| column.first_child());
        if let Some(line) = line.and_downcast::<gtk::Box>() {
            line.prepend(&check);
        }
        let _ = self.state().check.set(check);
        self
    }

    pub fn marked(&self) -> bool {
        self.state()
            .check
            .get()
            .is_some_and(|check| check.is_active())
    }

    pub fn set_marked(&self, marked: bool) {
        if let Some(check) = self.state().check.get() {
            self.quietly(|| check.set_active(marked));
        }
    }

    fn flipped(&self, marked: bool) {
        let state = self.state();
        if state.quiet.get() {
            return;
        }
        self.say(&t(if marked { "Marked" } else { "Not marked" }, &[]));
        let heard = state.marked.borrow().clone();
        if let Some(heard) = heard {
            heard(marked);
        }
    }

    pub fn page(&self) -> Option<Page> {
        self.state().page.borrow().upgrade()
    }

    pub fn label(&self) -> String {
        self.state().name.text().to_string()
    }

    pub fn value(&self) -> String {
        self.state().value.borrow().clone()
    }

    pub fn set(&self, value: &str) {
        let stored = self.quietly(|| self.state().control.set(value));
        match stored {
            Some(stored) => {
                self.state().value.replace(stored);
                self.describe();
            }
            None => log::warn(format_args!(
                "{} keeps {:?}: that isn't a value it takes",
                self.label(),
                self.value()
            )),
        }
    }

    pub fn status(&self, status: Option<Status>) {
        self.state().status.set(status);
        self.mark();
        self.describe();
    }

    fn mark(&self) {
        let state = self.state();
        let status = state.status.get();
        let going = matches!(status, Some(Status::Running | Status::NotRun));
        let found = state.found.get();
        if let Some(found) = found.filter(|_| status != Some(Status::Running)) {
            found.show(status.filter(|_| !going));
        }
        state.mark.show(status.filter(|_| found.is_none() || going));
        self.trim();
        if status == Some(Status::Fail) && found.is_none() {
            self.add_css_class("critical");
        } else {
            self.remove_css_class("critical");
        }
    }

    fn trim(&self) {
        let state = self.state();
        let title = state.name.parent();
        let layout = title.and_then(|title| title.layout_manager());
        if layout.is_none_or(|layout| !layout.is::<title::Beside>()) {
            return;
        }
        let one = state.mark.widget().get_visible();
        state.name.set_wrap(!one);
        state.name.set_has_tooltip(one);
        state.name.set_ellipsize(match one {
            true => gtk::pango::EllipsizeMode::End,
            false => gtk::pango::EllipsizeMode::None,
        });
    }

    fn describe(&self) {
        let state = self.state();
        let status = state.status.get().map(told);
        let mut said = status.into_iter().collect::<Vec<_>>();
        let [tag, own, beside] =
            [&state.tag, &state.whose, &state.beside].map(|label| label.text().to_string());
        let whose = match own.is_empty() {
            true => state.place.borrow().whose(),
            false => own,
        };
        let press = match state.heads.get() {
            true => state.control.spoken(&self.value()),
            false => String::new(),
        };
        let help = state.help.text().to_string();
        let words = [press, tag, whose, beside, state.control.told(), help];
        said.extend(words.into_iter().filter(|text| !text.is_empty()));
        said.extend(state.says.get().and_then(Says::told));
        self.update_property(&[gtk::accessible::Property::Description(&said.join(". "))]);
    }

    fn quietly<R>(&self, change: impl FnOnce() -> R) -> R {
        let quiet = &self.state().quiet;
        let was = quiet.replace(true);
        let result = change();
        quiet.set(was);
        result
    }

    fn report(&self, value: String) {
        self.state().value.replace(value.clone());
        self.describe();
        self.tell(&value);
    }

    fn tell(&self, value: &str) {
        let state = self.state();
        if state.quiet.get() {
            return;
        }
        self.say(&state.control.spoken(value));
        let changed = state.changed.borrow().clone();
        if let Some(changed) = changed {
            changed(value);
        }
    }

    fn say(&self, text: &str) {
        self.announce(text, gtk::AccessibleAnnouncementPriority::Medium);
    }

    pub(super) fn activated(&self) {
        self.state().control.activate(self);
    }

    pub(super) fn pressed(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        if self.focus_child().is_some() {
            return false;
        }
        match self.state().check.get() {
            Some(check) if key == gdk::Key::space => {
                check.set_active(!check.is_active());
                true
            }
            _ => self.state().control.key(self, key, shift),
        }
    }

    pub(super) fn hints(&self, editing: bool) -> Vec<Hint> {
        let marking = self.state().check.get().is_some() && !editing;
        let own = self.state().control.hints(editing);
        if marking {
            [said(&[("Space", "mark")]), own].concat()
        } else {
            own
        }
    }

    pub(super) fn matches(&self, query: &Query, page: &str) -> bool {
        query.finds(&[&self.state().words.borrow(), page])
    }

    pub(super) fn placed(&self) -> Place {
        self.state().place.borrow().clone()
    }

    pub(super) fn place(&self, page: WeakPage, place: Place) {
        self.state().page.replace(page);
        self.state().place.replace(place);
        self.describe();
    }

    pub(super) fn heads(&self) -> bool {
        self.state().heads.get()
    }

    pub(super) fn crown(&self) -> Option<gtk::Widget> {
        if self.heads() {
            return Some(self.state().name.clone().upcast());
        }
        let header = self
            .header()
            .filter(|header| header.has_css_class("heading"));
        header.and_then(|header| header.first_child())
    }

    pub(super) fn head(&self) {
        self.state().heads.set(true);
        self.add_css_class("heading");
        self.set_focusable(self.is_activatable());
    }

    pub(super) fn rule(&self, ruled: bool) {
        if ruled {
            self.add_css_class("ruled");
        } else {
            self.remove_css_class("ruled");
        }
    }

    pub(super) fn dress(&self) {
        let state = self.state();
        if !state.dressed.replace(true) {
            self.widen();
            state.control.dress();
        }
        let marked = state.place.borrow().marked() && !state.heads.get();
        if marked && state.found.get().is_none() {
            self.column();
            self.mark();
        }
    }

    pub(super) fn slim(&self) {
        let state = self.state();
        self.set_focusable(self.is_activatable());
        if state.dressed.replace(true) {
            return;
        }
        for label in [&state.name, &state.help] {
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
        let whole = gtk::pango::AttrList::new();
        whole.insert(gtk::pango::AttrInt::new_insert_hyphens(false));
        state.name.set_attributes(Some(&whole));
        state.help.set_max_width_chars(1);
        state.help.set_halign(gtk::Align::Fill);
        let title = state.name.parent();
        if let Some(title) = &title {
            title.set_layout_manager(Some(glib::Object::new::<title::Title>()));
        }
        if let Some(text) = title.and_then(|title| title.parent()) {
            text.add_css_class("text");
            state.control.slim(self, &text);
        }
    }

    fn boxes(&self) -> Option<[gtk::Box; 3]> {
        let column = self.child().and_downcast::<gtk::Box>()?;
        let line = column.first_child().and_downcast::<gtk::Box>()?;
        let text = self.state().help.parent().and_downcast::<gtk::Box>()?;
        Some([column, line, text])
    }

    fn widen(&self) {
        let state = self.state();
        let Some([column, line, text]) = self.boxes() else {
            return;
        };
        column.set_spacing(BELOW);
        text.add_css_class("text");
        text.set_spacing(0);
        state.help.set_halign(gtk::Align::Fill);
        state.help.set_max_width_chars(-1);
        let (most, folds) = (state.control.sentence(), state.control.folds());
        line.set_layout_manager(Some(line::Line::new(most, folds)));
        let ends = [&state.whose, &state.beside].map(|label| label.parent());
        let [Some(title), Some(right)] = ends.map(|parent| parent.and_downcast::<gtk::Box>())
        else {
            return;
        };
        if state.heads.get() {
            state.name.set_hexpand(true);
            title.remove(&state.whose);
            state.whose.set_valign(gtk::Align::Center);
            right.prepend(&state.whose);
        } else {
            title.set_layout_manager(Some(glib::Object::new::<title::Beside>()));
            state.name.connect_query_tooltip(|name, _, _, _, tooltip| {
                tooltip.set_text(Some(&name.text()));
                name.layout().is_ellipsized()
            });
            self.trim();
        }
    }

    fn column(&self) {
        let state = self.state();
        let Some([_, line, _]) = self.boxes() else {
            return;
        };
        let found = Mark::new(Status::NotRun);
        found.show(None);
        found.widget().add_css_class("chip");
        found.widget().set_halign(gtk::Align::Start);
        found
            .widget()
            .update_state(&[gtk::accessible::State::Hidden(true)]);
        let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        slot.add_css_class("found");
        slot.set_valign(gtk::Align::Start);
        slot.append(found.widget());
        line.prepend(&slot);
        let _ = state.found.set(found);
    }

    pub(super) fn release(&self) {
        let state = self.state();
        state.changed.take();
        state.marked.take();
        state.page.take();
    }
}
