use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;

use super::Leap;

const STILL: Duration = Duration::from_millis(150);
const RESTING: Duration = Duration::from_millis(850);
const SEEN: Duration = Duration::from_millis(600);
const GLIDE: f64 = 200_000.0;
const TURN: f64 = 96.0;
const FINGER: f64 = 2.5;
const HAIR: f64 = 0.5;
const LAID: u32 = 2;

pub type Span = (f64, f64);

#[derive(Clone, Debug, Default)]
pub struct Stops {
    pub at: Vec<f64>,
    pub held: Option<Span>,
}

type Found = Rc<dyn Fn(&Slide) -> Stops>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Rest {
    #[default]
    Top,
    Middle,
    Nowhere,
}

#[derive(Clone)]
pub struct Slide(Rc<Inner>);

pub(super) struct WeakSlide(Weak<Inner>);

impl WeakSlide {
    pub(super) fn upgrade(&self) -> Option<Slide> {
        self.0.upgrade().map(Slide)
    }
}

struct Inner {
    root: gtk::Overlay,
    view: gtk::ScrolledWindow,
    bar: gtk::Scrollbar,
    child: gtk::Widget,
    quiet: bool,
    stops: RefCell<Option<Found>>,
    waits: RefCell<Option<glib::SourceId>>,
    glides: RefCell<Option<gtk::TickCallbackId>>,
    rest: Cell<Rest>,
    keeps: Cell<bool>,
    kept: Cell<Option<Span>>,
    fingers: Cell<bool>,
    placing: Cell<bool>,
    mending: Cell<bool>,
    turned: Cell<f64>,
    foot: Cell<f64>,
}

impl Slide {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Slide {
        Slide::build(child, false)
    }

    pub fn quiet(child: &impl IsA<gtk::Widget>) -> Slide {
        Slide::build(child, true)
    }

    fn build(child: &impl IsA<gtk::Widget>, quiet: bool) -> Slide {
        let view = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .vexpand(true)
            .child(child)
            .build();
        let bar = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&view.vadjustment()));
        bar.add_css_class("edge");
        bar.set_halign(gtk::Align::End);
        bar.set_visible(false);
        if quiet {
            bar.add_css_class("quiet");
            bar.set_can_target(false);
        }
        let root = gtk::Overlay::builder().child(&view).vexpand(true).build();
        root.add_overlay(&bar);
        let slide = Slide(Rc::new(Inner {
            root,
            view,
            bar,
            child: child.clone().upcast(),
            quiet,
            stops: RefCell::default(),
            waits: RefCell::default(),
            glides: RefCell::default(),
            rest: Cell::default(),
            keeps: Cell::new(false),
            kept: Cell::default(),
            fingers: Cell::new(false),
            placing: Cell::new(false),
            mending: Cell::new(false),
            turned: Cell::new(0.0),
            foot: Cell::new(0.0),
        }));
        slide.listen();
        slide
    }

    pub(super) fn downgrade(&self) -> WeakSlide {
        WeakSlide(Rc::downgrade(&self.0))
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    pub fn view(&self) -> &gtk::ScrolledWindow {
        &self.0.view
    }

    pub fn stop_at(&self, found: impl Fn(&Slide) -> Stops + 'static) {
        self.0.stops.replace(Some(Rc::new(found)));
    }

    pub(super) fn foot(&self, high: i32) {
        self.0.foot.set(high.into());
    }

    pub(super) fn keep(&self) {
        self.0.keeps.set(true);
    }

    pub fn span(&self, widget: &impl IsA<gtk::Widget>) -> Option<Span> {
        let child = &self.0.child;
        let (bounds, whole) = (widget.compute_bounds(child)?, child.compute_bounds(child)?);
        let top = f64::from(bounds.y() - whole.y());
        let height = f64::from(bounds.height());
        (height > 0.0).then_some((top, top + height))
    }

    pub(super) fn beyond<W: IsA<gtk::Widget>>(
        &self,
        own: &W,
        mut all: Vec<W>,
        leap: Leap,
    ) -> Option<W> {
        if leap.way < 0 {
            all.reverse();
        }
        let at = all.iter().position(|each| each == own)?;
        let ahead = &all[at + 1..];
        if leap.whole {
            return ahead.last().cloned();
        }
        let (from, _) = self.span(own)?;
        let page = self.0.page();
        let near = |each: &&W| {
            let top = self.span(*each).map(|(top, _)| top);
            top.is_some_and(|top| (top - from).abs() <= page)
        };
        let furthest = ahead.iter().take_while(near).last();
        furthest.or(ahead.first()).cloned()
    }

    pub fn to(&self, value: f64) {
        self.0.rest.set(match value > HAIR {
            true => Rest::Nowhere,
            false => Rest::Top,
        });
        self.0.kept.set(None);
        self.0.place(value);
        self.0.laid();
    }

    pub fn see(&self, around: Span, own: Span) {
        if self.0.along().page_size() > own.1 - own.0 {
            self.0.rest.set(Rest::Nowhere);
        }
        self.show(around, own);
    }

    pub(super) fn show(&self, around: Span, own: Span) {
        self.0.kept.set(Some(own));
        if self.0.touched() {
            return;
        }
        let from = self.0.along().value();
        self.0.place(self.0.sight(from, around, own));
    }

    pub fn centre(&self, own: Span) {
        if self.0.touched() {
            return;
        }
        self.0.rest.set(Rest::Middle);
        self.0.place(self.0.middle(own));
    }

    pub fn touches(&self, own: Span) -> bool {
        let along = self.0.along();
        own.1 > along.value() && own.0 < along.value() + along.page_size()
    }

    fn listen(&self) {
        let along = self.0.along();
        let weak = Rc::downgrade(&self.0);
        along.connect_value_changed(move |_| with(&weak, Inner::stirred));
        let weak = Rc::downgrade(&self.0);
        along.connect_changed(move |_| with(&weak, Inner::changed));
        self.wheel(&self.0.view, false);
        let press = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(&self.0);
        press.connect_pressed(move |_, _, _, _| {
            with(&weak, |inner| {
                inner.rest.set(Rest::Nowhere);
                inner.halt();
            });
        });
        self.0.view.add_controller(press);
    }

    pub(super) fn wheel(&self, over: &impl IsA<gtk::Widget>, beside: bool) {
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&self.0);
        wheel.connect_scroll(move |wheel, _, by| {
            let inner = weak.upgrade().filter(|inner| inner.over(wheel));
            let Some(inner) = inner else {
                return glib::Propagation::Proceed;
            };
            inner.halt();
            let clicked = wheel.unit() == gdk::ScrollUnit::Wheel;
            inner.fingers.set(!clicked);
            if clicked {
                return glib::Propagation::from(inner.turn(by));
            }
            if beside {
                let along = inner.along();
                along.set_value(along.value() + by * FINGER);
            }
            glib::Propagation::from(beside)
        });
        let weak = Rc::downgrade(&self.0);
        wheel.connect_scroll_end(move |_| {
            with(&weak, |inner| {
                inner.fingers.set(false);
                inner.wait(STILL, Inner::still);
            });
        });
        over.add_controller(wheel);
    }
}

fn with(weak: &Weak<Inner>, act: impl FnOnce(&Rc<Inner>)) {
    if let Some(inner) = weak.upgrade() {
        act(&inner);
    }
}

impl Inner {
    fn along(&self) -> gtk::Adjustment {
        self.view.vadjustment()
    }

    fn over(&self, wheel: &gtk::EventControllerScroll) -> bool {
        let own = self.view.native().and_then(|native| native.surface());
        let event = wheel.current_event().and_then(|event| event.surface());
        event == own
    }

    fn touched(&self) -> bool {
        let flags = self.root.state_flags();
        flags.contains(gtk::StateFlags::ACTIVE)
    }

    fn page(&self) -> f64 {
        match self.foot.get() {
            foot if foot > 0.0 => f64::from(self.root.height()) - foot,
            _ => self.along().page_size(),
        }
    }

    fn most(&self) -> f64 {
        let along = self.along();
        along.upper() - along.page_size()
    }

    fn stops(self: &Rc<Self>) -> Stops {
        let found = self.stops.borrow().clone();
        let found = found.map(|found| found(&Slide(self.clone())));
        let mut stops = found.unwrap_or_default();
        stops.at.push(0.0);
        stops.at.sort_by(f64::total_cmp);
        stops
    }

    fn wait(self: &Rc<Self>, time: Duration, act: impl FnOnce(&Rc<Inner>) + 'static) {
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(time, move || {
            with(&weak, |inner| {
                inner.waits.take();
                act(inner);
            });
        });
        if let Some(before) = self.waits.replace(Some(id)) {
            before.remove();
        }
    }

    fn stirred(self: &Rc<Self>) {
        if !self.placing.get() && !self.mending.get() {
            self.rest.set(Rest::Nowhere);
        }
        self.bar.add_css_class("moving");
        self.bar.set_can_target(true);
        self.wait(STILL, Inner::still);
    }

    fn still(self: &Rc<Self>) {
        if self.touched() {
            self.wait(STILL, Inner::still);
            return;
        }
        if self.fingers.replace(false) {
            self.wait(RESTING, Inner::still);
            return;
        }
        if let Some(goal) = self.goal() {
            self.glide(goal);
        }
        self.wait(SEEN, |inner| {
            inner.bar.remove_css_class("moving");
            inner.bar.set_can_target(!inner.quiet);
        });
    }

    fn changed(self: &Rc<Self>) {
        if self.mending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            with(&weak, |inner| {
                inner.mending.set(false);
                inner.mend();
            });
        });
    }

    fn mend(self: &Rc<Self>) {
        self.bar.set_visible(self.most() > HAIR);
        let given = self.child.margin_bottom();
        let most = self.most() - f64::from(given);
        let stops = self.stops();
        let last = stops.at.iter().find(|stop| **stop >= most - HAIR);
        let wanted = match last {
            Some(last) if most > HAIR => (last - most).round() as i32,
            _ => 0,
        };
        if wanted != given {
            self.child.set_margin_bottom(wanted.max(0));
            return;
        }
        if self.touched() {
            self.wait(STILL, Inner::still);
            return;
        }
        let still = self.waits.borrow().is_none() && self.glides.borrow().is_none();
        let goal = match (self.rest.get(), stops.held) {
            (Rest::Top, Some(held)) if held.1 > self.page() + HAIR => {
                let after = stops.at.iter().find(|stop| **stop > held.1 + HAIR);
                let around = (held.0, after.copied().unwrap_or(f64::MAX));
                Some(self.sight(0.0, around, held))
            }
            (Rest::Top, _) => Some(0.0),
            (Rest::Middle, Some(held)) => Some(self.middle(held)),
            _ => {
                let pushed = stops.held.and_then(|held| self.pushed(held));
                pushed.or_else(|| self.goal().filter(|_| still))
            }
        };
        self.kept.set(stops.held);
        goal.into_iter().for_each(|goal| self.place(goal));
    }

    fn pushed(&self, held: Span) -> Option<f64> {
        let along = self.along();
        let (value, page) = (along.value(), along.page_size());
        let before = self.kept.get().filter(|_| self.keeps.get())?;
        let seen = before.0 >= value - HAIR && before.1 <= value + page + HAIR;
        let by = held.0 - before.0;
        (seen && by.abs() > HAIR).then_some(value + by)
    }

    fn laid(self: &Rc<Self>) {
        let (weak, frames) = (Rc::downgrade(self), Cell::new(0));
        self.view.add_tick_callback(move |_, _| {
            frames.set(frames.get() + 1);
            if frames.get() < LAID {
                return glib::ControlFlow::Continue;
            }
            with(&weak, Inner::mend);
            glib::ControlFlow::Break
        });
    }

    fn place(self: &Rc<Self>, value: f64) {
        self.halt();
        self.view.set_kinetic_scrolling(false);
        self.view.set_kinetic_scrolling(true);
        self.placing.set(true);
        self.along().set_value(value);
        self.placing.set(false);
    }

    fn middle(self: &Rc<Self>, own: Span) -> f64 {
        let goal = (own.0 + own.1 - self.page()) / 2.0;
        let nearest = self.stops().at.into_iter().min_by(|one, other| {
            let away = |stop: &f64| (stop - goal).abs();
            away(one).total_cmp(&away(other))
        });
        nearest.unwrap_or(goal)
    }

    fn goal(self: &Rc<Self>) -> Option<f64> {
        let along = self.along();
        let (value, page) = (along.value(), along.page_size());
        if value <= HAIR || value >= self.most() - HAIR {
            return None;
        }
        let stops = self.stops();
        let (below, above) = self.between(&stops.at, value)?;
        if value - below < HAIR {
            return None;
        }
        let up = value - below <= above - value;
        let up = match stops.held {
            Some((top, end)) if top >= value - HAIR && end <= value + page + HAIR => {
                (up || top < above) && end <= below + page
            }
            _ => up,
        };
        Some(if up { below } else { above })
    }

    fn between(&self, stops: &[f64], value: f64) -> Option<Span> {
        let below = stops.iter().rev().find(|stop| **stop <= value + HAIR)?;
        let above = stops.iter().find(|stop| **stop > value + HAIR)?;
        let near = above - below <= self.along().page_size() / 3.0;
        near.then_some((*below, *above))
    }

    fn sight(self: &Rc<Self>, from: f64, around: Span, own: Span) -> f64 {
        let page = self.page();
        if page < HAIR {
            return from;
        }
        let around = (around.0, around.1.min(self.along().upper()));
        let fits = around.1 - around.0 <= page;
        let (low, high) = if fits { around } else { own };
        let stops = self.stops().at;
        let mut goal = from;
        if high > goal + page + HAIR {
            let least = high - page;
            let next = stops.iter().find(|stop| **stop >= least - HAIR);
            goal = next.copied().filter(|next| *next <= own.0).unwrap_or(least);
        }
        if low < goal - HAIR {
            let last = stops.iter().rev().find(|stop| **stop <= low + HAIR);
            let last = last.filter(|last| high <= **last + page + HAIR);
            goal = last.copied().unwrap_or(low);
        }
        if own.1 - own.0 > page && goal > own.0 {
            goal = own.0;
        }
        goal
    }

    fn turn(self: &Rc<Self>, by: f64) -> bool {
        if self.most() <= HAIR {
            return false;
        }
        let before = self.turned.get();
        let turned = if before * by < 0.0 { by } else { before + by };
        let whole = turned.trunc();
        self.turned.set(turned - whole);
        if whole == 0.0 {
            return true;
        }
        let along = self.along();
        let value = along.value();
        let goal = value + whole * TURN;
        let stops = self.stops().at;
        let settles = self.between(&stops, goal).is_some();
        let away = |stop: &f64| (stop - goal).abs();
        let onward = stops.into_iter();
        let onward = onward.filter(|stop| (stop - value) * whole > HAIR);
        let nearest = onward.min_by(|one, other| away(one).total_cmp(&away(other)));
        let near = nearest.filter(|stop| settles || away(stop) < TURN);
        self.rest.set(Rest::Nowhere);
        self.place(near.unwrap_or(goal));
        true
    }

    fn halt(self: &Rc<Self>) {
        if let Some(gliding) = self.glides.take() {
            gliding.remove();
            self.wait(STILL, Inner::still);
        }
    }

    fn glide(self: &Rc<Self>, goal: f64) {
        self.halt();
        let along = self.along();
        let moves = gtk::Settings::default().is_none_or(|all| all.is_gtk_enable_animations());
        if !moves {
            along.set_value(goal);
            return;
        }
        let (from, began) = (along.value(), Cell::new(None));
        let weak = Rc::downgrade(self);
        let id = self.view.add_tick_callback(move |view, clock| {
            let now = clock.frame_time();
            let start = began.get().unwrap_or(now);
            began.set(Some(start));
            let part = ((now - start) as f64 / GLIDE).min(1.0);
            let eased = 1.0 - (1.0 - part).powi(5);
            let next = from + (goal - from) * eased;
            view.vadjustment().set_value(next.round());
            if part < 1.0 {
                return glib::ControlFlow::Continue;
            }
            with(&weak, |inner| {
                inner.glides.take();
            });
            glib::ControlFlow::Break
        });
        self.glides.replace(Some(id));
    }
}
