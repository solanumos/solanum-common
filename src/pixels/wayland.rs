use std::io;
use std::time::Duration;

use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle, RegistrationToken};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_keyboard::WlKeyboard;
use smithay_client_toolkit::reexports::client::protocol::wl_output::{Transform, WlOutput};
use smithay_client_toolkit::reexports::client::protocol::wl_pointer::WlPointer;
use smithay_client_toolkit::reexports::client::protocol::wl_seat::WlSeat;
use smithay_client_toolkit::reexports::client::protocol::wl_shm;
use smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface;
use smithay_client_toolkit::reexports::client::{Connection, Dispatch, QueueHandle, delegate_noop};
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewport::WpViewport;
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers as Held, RepeatInfo,
};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
    SessionLockSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer as Depth, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_session_lock, delegate_shm, registry_handlers,
};

use super::Canvas;
use crate::log;
use crate::sway::{Rect, Sway};

const NUDGE: &str = "gaps inner current plus 0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    Background,
    Bottom,
    Top,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    layer: Layer,
    edges: Vec<Edge>,
    width: u32,
    height: u32,
    exclusive: i32,
    keyboard: bool,
    input: bool,
    pointer: bool,
}

impl Surface {
    pub fn new(layer: Layer) -> Surface {
        Surface {
            layer,
            edges: Vec::new(),
            width: 0,
            height: 0,
            exclusive: 0,
            keyboard: false,
            input: true,
            pointer: true,
        }
    }

    pub fn edges(mut self, edges: &[Edge]) -> Surface {
        self.edges = edges.to_vec();
        self
    }

    pub fn size(mut self, width: u32, height: u32) -> Surface {
        self.width = width;
        self.height = height;
        self
    }

    pub fn exclusive(mut self, zone: i32) -> Surface {
        self.exclusive = zone;
        self
    }

    pub fn keyboard(mut self) -> Surface {
        self.keyboard = true;
        self
    }

    pub fn click_through(mut self) -> Surface {
        self.input = false;
        self
    }

    pub fn hide_pointer(mut self) -> Surface {
        self.pointer = false;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub name: String,
    pub area: Rect,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub screen: String,
    pub index: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub sym: Keysym,
    pub text: Option<String>,
    pub modifiers: Modifiers,
    pub repeat: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key(Key),
    Modifiers(Modifiers),
    Enter {
        place: Place,
        x: f64,
        y: f64,
    },
    Leave {
        place: Place,
    },
    Motion {
        place: Place,
        x: f64,
        y: f64,
    },
    Press {
        place: Place,
        button: u32,
        x: f64,
        y: f64,
    },
    Release {
        place: Place,
        button: u32,
        x: f64,
        y: f64,
    },
    Scroll {
        place: Place,
        x: f64,
        y: f64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Act {
    pub redraw: bool,
    pub quit: bool,
    pub unlock: bool,
    pub tick: Option<Duration>,
}

impl Act {
    pub const NONE: Act = Act {
        redraw: false,
        quit: false,
        unlock: false,
        tick: None,
    };
    pub const REDRAW: Act = Act {
        redraw: true,
        ..Act::NONE
    };
    pub const QUIT: Act = Act {
        quit: true,
        ..Act::NONE
    };
    pub const UNLOCK: Act = Act {
        unlock: true,
        ..Act::NONE
    };

    pub fn after(self, wait: Duration) -> Act {
        Act {
            tick: Some(wait),
            ..self
        }
    }
}

pub struct Sender<T>(channel::Sender<T>);

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Sender<T> {
        Sender(self.0.clone())
    }
}

impl<T> Sender<T> {
    pub fn send(&self, message: T) -> bool {
        self.0.send(message).is_ok()
    }
}

pub trait Program: 'static {
    type Message: Send + 'static;

    fn draw(&mut self, place: &Place, canvas: &mut Canvas<'_>);

    fn start(&mut self, _sender: Sender<Self::Message>) -> Act {
        Act::NONE
    }

    fn surfaces(&mut self, _screen: &Screen, _screens: &[Screen]) -> Vec<Surface> {
        Vec::new()
    }

    fn input(&mut self, _input: &Input) -> Act {
        Act::NONE
    }

    fn focus(&mut self, _place: &Place, _focused: bool) -> Act {
        Act::NONE
    }

    fn tick(&mut self) -> Act {
        Act::NONE
    }

    fn message(&mut self, _message: Self::Message) -> Act {
        Act::NONE
    }

    fn locked(&mut self) -> Act {
        Act::NONE
    }
}

enum Kind {
    Layer(LayerSurface),
    Lock(SessionLockSurface),
}

impl Kind {
    fn surface(&self) -> &WlSurface {
        match self {
            Kind::Layer(layer) => layer.wl_surface(),
            Kind::Lock(lock) => lock.wl_surface(),
        }
    }
}

struct Shown {
    place: Place,
    output: WlOutput,
    kind: Kind,
    wanted: (u32, u32),
    size: (u32, u32),
    scale: f64,
    viewport: Option<WpViewport>,
    fraction: Option<WpFractionalScaleV1>,
    buffer: Option<Buffer>,
    configured: bool,
    waiting: bool,
    dirty: bool,
    pointer: bool,
}

impl Drop for Shown {
    fn drop(&mut self) {
        if let Some(viewport) = &self.viewport {
            viewport.destroy();
        }
        if let Some(fraction) = &self.fraction {
            fraction.destroy();
        }
    }
}

struct Repeating {
    keyboard: WlKeyboard,
    event: KeyEvent,
    token: RegistrationToken,
}

struct State<P: Program> {
    program: P,
    name: String,
    qh: QueueHandle<State<P>>,
    handle: LoopHandle<'static, State<P>>,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    layers: Option<LayerShell>,
    lock: Option<SessionLock>,
    viewporter: Option<WpViewporter>,
    fractions: Option<WpFractionalScaleManagerV1>,
    cursors: Option<CursorShapeManager>,
    shown: Vec<Shown>,
    screens: Vec<(WlOutput, Screen, Vec<Surface>)>,
    keyboards: Vec<(WlSeat, WlKeyboard)>,
    pointers: Vec<(WlSeat, WlPointer, Option<WpCursorShapeDeviceV1>)>,
    modifiers: Modifiers,
    repeat: Option<(Duration, Duration)>,
    repeating: Option<Repeating>,
    timer: Option<RegistrationToken>,
    locked: bool,
    unlocking: bool,
    unlocked: bool,
    quit: bool,
    failure: Option<String>,
}

fn failed(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    for byte in bytes.iter_mut() {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

pub fn layers<P: Program>(name: &str, program: P) -> io::Result<()> {
    run(program, name, false)
}

pub fn lock<P: Program>(program: P) -> io::Result<()> {
    run(program, "lock", true)
}

fn run<P: Program>(program: P, name: &str, locking: bool) -> io::Result<()> {
    let connection = Connection::connect_to_env().map_err(failed)?;
    let (globals, queue) = registry_queue_init::<State<P>>(&connection).map_err(failed)?;
    let qh = queue.handle();
    let mut events: EventLoop<'static, State<P>> = EventLoop::try_new().map_err(failed)?;
    let handle = events.handle();
    WaylandSource::new(connection.clone(), queue)
        .insert(handle.clone())
        .map_err(|error| failed(error.error))?;
    let compositor = CompositorState::bind(&globals, &qh).map_err(failed)?;
    let shm = Shm::bind(&globals, &qh).map_err(failed)?;
    let pool = SlotPool::new(1 << 20, &shm).map_err(failed)?;
    let (layers, lock) = if locking {
        let manager = SessionLockState::new(&globals, &qh);
        (None, Some(manager.lock(&qh).map_err(failed)?))
    } else {
        let layers = LayerShell::bind(&globals, &qh).map_err(failed)?;
        (Some(layers), None)
    };
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let fractions = match viewporter {
        Some(_) => globals.bind(&qh, 1..=1, ()).ok(),
        None => None,
    };
    let cursors = CursorShapeManager::bind(&globals, &qh).ok();
    let mut state = State {
        program,
        name: name.to_string(),
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        qh,
        handle: handle.clone(),
        compositor,
        shm,
        pool,
        layers,
        lock,
        viewporter,
        fractions,
        cursors,
        shown: Vec::new(),
        screens: Vec::new(),
        keyboards: Vec::new(),
        pointers: Vec::new(),
        modifiers: Modifiers::default(),
        repeat: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeating: None,
        timer: None,
        locked: false,
        unlocking: false,
        unlocked: false,
        quit: false,
        failure: None,
    };
    let (sender, messages) = channel::channel();
    handle
        .insert_source(messages, |event, _, state: &mut State<P>| {
            if let channel::Event::Msg(message) = event {
                let act = state.program.message(message);
                state.act(act);
            }
        })
        .map_err(|error| failed(error.error))?;
    let act = state.program.start(Sender(sender));
    state.act(act);
    while !state.quit {
        events.dispatch(None, &mut state).map_err(failed)?;
    }
    connection.flush().map_err(failed)?;
    if state.unlocked {
        connection.roundtrip().map_err(failed)?;
    }
    match state.failure.take() {
        Some(failure) => Err(io::Error::other(failure)),
        None if locking && !state.unlocked => Err(io::Error::other(
            "the lock ended with the session still locked",
        )),
        None => Ok(()),
    }
}

impl<P: Program> State<P> {
    fn act(&mut self, act: Act) {
        if act.redraw {
            for index in 0..self.shown.len() {
                self.shown[index].dirty = true;
                self.draw(index);
            }
        }
        if let Some(wait) = act.tick {
            self.schedule(wait);
        }
        if act.unlock {
            self.unlocking = true;
            self.unlock();
        }
        if act.quit {
            self.quit = true;
        }
    }

    fn schedule(&mut self, wait: Duration) {
        if let Some(token) = self.timer.take() {
            self.handle.remove(token);
        }
        let timer = Timer::from_duration(wait);
        self.timer = self
            .handle
            .insert_source(timer, |_, _, state: &mut State<P>| {
                state.timer = None;
                let act = state.program.tick();
                state.act(act);
                TimeoutAction::Drop
            })
            .ok();
    }

    fn unlock(&mut self) {
        if !self.unlocking || !self.locked {
            return;
        }
        if let Some(lock) = self.lock.take() {
            lock.unlock();
            self.unlocked = true;
        }
        self.shown.clear();
        self.quit = true;
    }

    fn find(&self, surface: &WlSurface) -> Option<usize> {
        self.shown
            .iter()
            .position(|shown| shown.kind.surface() == surface)
    }

    fn focused(&mut self, surface: &WlSurface, focused: bool) {
        if let Some(index) = self.find(surface) {
            let place = self.shown[index].place.clone();
            let act = self.program.focus(&place, focused);
            self.act(act);
        }
    }

    fn screen(&self, output: &WlOutput) -> Option<(Screen, f64)> {
        let info = self.outputs.info(output)?;
        let (x, y) = info.logical_position.unwrap_or(info.location);
        let (width, height) = info.logical_size.unwrap_or_default();
        let screen = Screen {
            name: info.name.clone().unwrap_or_default(),
            area: Rect {
                x,
                y,
                width,
                height,
            },
        };
        Some((screen, f64::from(info.scale_factor.max(1))))
    }

    fn rebuild(&mut self, gone: Option<&WlOutput>) {
        let mut found = Vec::new();
        for output in self.outputs.outputs() {
            if Some(&output) == gone {
                continue;
            }
            let Some((screen, scale)) = self.screen(&output) else {
                continue;
            };
            if self.lock.is_some() || (screen.area.width > 0 && screen.area.height > 0) {
                found.push((output, screen, scale));
            }
        }
        let present = |output: &WlOutput| found.iter().any(|(known, ..)| known == output);
        self.shown.retain(|shown| present(&shown.output));
        self.screens.retain(|(output, ..)| present(output));
        let screens: Vec<Screen> = found.iter().map(|(_, screen, _)| screen.clone()).collect();
        for (output, screen, scale) in found {
            let wanted = match self.lock {
                Some(_) => Vec::new(),
                None => self.program.surfaces(&screen, &screens),
            };
            let locked = self.lock.is_some();
            let same = self.screens.iter().any(|(known, seen, asked)| {
                known == &output && (locked || (seen == &screen && asked == &wanted))
            });
            if same {
                continue;
            }
            self.shown.retain(|shown| shown.output != output);
            self.screens.retain(|(known, ..)| known != &output);
            self.show(&output, &screen, scale, &wanted);
            self.screens.push((output, screen, wanted));
        }
    }

    fn show(&mut self, output: &WlOutput, screen: &Screen, scale: f64, wanted: &[Surface]) {
        if let Some(lock) = &self.lock {
            let surface = self.compositor.create_surface(&self.qh);
            let surface = lock.create_lock_surface(surface, output, &self.qh);
            let place = Place {
                screen: screen.name.clone(),
                index: 0,
            };
            self.add(Kind::Lock(surface), output, place, (0, 0), scale, true);
            return;
        }
        let Some(layers) = &self.layers else {
            return;
        };
        let mut made = Vec::new();
        for (index, wanted) in wanted.iter().enumerate() {
            let surface = self.compositor.create_surface(&self.qh);
            let depth = match wanted.layer {
                Layer::Background => Depth::Background,
                Layer::Bottom => Depth::Bottom,
                Layer::Top => Depth::Top,
                Layer::Overlay => Depth::Overlay,
            };
            let layer = layers.create_layer_surface(
                &self.qh,
                surface,
                depth,
                Some(self.name.clone()),
                Some(output),
            );
            let mut anchor = Anchor::empty();
            for edge in &wanted.edges {
                anchor |= match edge {
                    Edge::Top => Anchor::TOP,
                    Edge::Bottom => Anchor::BOTTOM,
                    Edge::Left => Anchor::LEFT,
                    Edge::Right => Anchor::RIGHT,
                };
            }
            layer.set_anchor(anchor);
            layer.set_size(wanted.width, wanted.height);
            layer.set_exclusive_zone(wanted.exclusive);
            layer.set_keyboard_interactivity(if wanted.keyboard {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            });
            if !wanted.input {
                if let Ok(region) = Region::new(&self.compositor) {
                    layer.set_input_region(Some(region.wl_region()));
                }
            }
            let place = Place {
                screen: screen.name.clone(),
                index,
            };
            made.push((layer, place, (wanted.width, wanted.height), wanted.pointer));
        }
        for (layer, place, size, pointer) in made {
            layer.commit();
            self.add(Kind::Layer(layer), output, place, size, scale, pointer);
        }
    }

    fn add(
        &mut self,
        kind: Kind,
        output: &WlOutput,
        place: Place,
        wanted: (u32, u32),
        scale: f64,
        pointer: bool,
    ) {
        let surface = kind.surface().clone();
        let viewport = self
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, &self.qh, ()));
        let fraction = self
            .fractions
            .as_ref()
            .map(|fractions| fractions.get_fractional_scale(&surface, &self.qh, surface.clone()));
        self.shown.push(Shown {
            place,
            output: output.clone(),
            kind,
            wanted,
            size: (0, 0),
            scale,
            viewport,
            fraction,
            buffer: None,
            configured: false,
            waiting: false,
            dirty: true,
            pointer,
        });
    }

    fn configured(&mut self, index: usize, (width, height): (u32, u32)) {
        let shown = &mut self.shown[index];
        let width = if width == 0 { shown.wanted.0 } else { width };
        let height = if height == 0 { shown.wanted.1 } else { height };
        shown.size = (width.max(1), height.max(1));
        shown.configured = true;
        shown.dirty = true;
        self.draw(index);
    }

    fn rescale(&mut self, index: usize, scale: f64) {
        let shown = &mut self.shown[index];
        if (shown.scale - scale).abs() > f64::EPSILON {
            shown.scale = scale;
            shown.dirty = true;
            self.draw(index);
        }
    }

    fn draw(&mut self, index: usize) {
        let State {
            program,
            pool,
            shown,
            qh,
            ..
        } = self;
        let shown = &mut shown[index];
        if !shown.dirty || !shown.configured || shown.waiting {
            return;
        }
        let (width, height) = (shown.size.0 as i32, shown.size.1 as i32);
        let (columns, rows) = Canvas::pixels(width, height, shown.scale);
        let stride = columns * 4;
        let format = wl_shm::Format::Argb8888;
        let reused = shown
            .buffer
            .take()
            .filter(|buffer| buffer.height() == rows && buffer.stride() == stride)
            .filter(|buffer| pool.canvas(buffer).is_some());
        let buffer = match reused {
            Some(buffer) => buffer,
            None => match pool.create_buffer(columns, rows, stride, format) {
                Ok((buffer, _)) => buffer,
                Err(error) => {
                    log::warn(format_args!(
                        "{}: no room to draw: {error}",
                        shown.place.screen
                    ));
                    return;
                }
            },
        };
        let Some(pixels) = pool.canvas(&buffer) else {
            return;
        };
        match Canvas::new(pixels, width, height, shown.scale) {
            Ok(mut canvas) => program.draw(&shown.place, &mut canvas),
            Err(error) => {
                log::warn(format_args!("{}: can't draw: {error}", shown.place.screen));
                return;
            }
        }
        let surface = shown.kind.surface();
        match &shown.viewport {
            Some(viewport) => viewport.set_destination(width, height),
            None => surface.set_buffer_scale(shown.scale as i32),
        }
        surface.damage_buffer(0, 0, columns, rows);
        surface.frame(qh, surface.clone());
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
        shown.dirty = false;
        shown.waiting = true;
        shown.buffer = Some(buffer);
    }

    fn press(&mut self, keyboard: &WlKeyboard, event: KeyEvent) {
        self.stop_repeat();
        let repeat = self.repeat.filter(|_| !event.keysym.is_modifier_key());
        if let Some((delay, gap)) = repeat {
            let timer = Timer::from_duration(delay);
            let token = self
                .handle
                .insert_source(timer, move |_, _, state: &mut State<P>| {
                    let Some(repeating) = &state.repeating else {
                        return TimeoutAction::Drop;
                    };
                    let event = repeating.event.clone();
                    state.key(event, true);
                    TimeoutAction::ToDuration(gap)
                });
            if let Ok(token) = token {
                self.repeating = Some(Repeating {
                    keyboard: keyboard.clone(),
                    event: event.clone(),
                    token,
                });
            }
        }
        self.key(event, false);
    }

    fn stop_repeat(&mut self) {
        if let Some(repeating) = self.repeating.take() {
            self.handle.remove(repeating.token);
            if let Some(text) = repeating.event.utf8 {
                wipe(text);
            }
        }
    }

    fn drop_keyboard(&mut self, seat: &WlSeat) {
        let Some(at) = self.keyboards.iter().position(|(each, _)| each == seat) else {
            return;
        };
        let (_, keyboard) = self.keyboards.remove(at);
        let held = self
            .repeating
            .as_ref()
            .is_some_and(|repeating| repeating.keyboard == keyboard);
        if held {
            self.stop_repeat();
        }
        keyboard.release();
    }

    fn drop_pointer(&mut self, seat: &WlSeat) {
        if let Some(at) = self.pointers.iter().position(|(each, _, _)| each == seat) {
            let (_, pointer, shape) = self.pointers.remove(at);
            if let Some(shape) = shape {
                shape.destroy();
            }
            pointer.release();
        }
    }

    fn point(&self, pointer: &WlPointer, serial: u32, shown: bool) {
        if !shown {
            pointer.set_cursor(serial, None, 0, 0);
            return;
        }
        let shape = self
            .pointers
            .iter()
            .find(|(_, each, _)| each == pointer)
            .and_then(|(_, _, shape)| shape.as_ref());
        if let Some(shape) = shape {
            shape.set_shape(serial, Shape::Default);
        }
    }

    fn key(&mut self, event: KeyEvent, repeat: bool) {
        let input = Input::Key(Key {
            sym: event.keysym,
            text: event.utf8,
            modifiers: self.modifiers,
            repeat,
        });
        let act = self.program.input(&input);
        if let Input::Key(Key {
            text: Some(text), ..
        }) = input
        {
            wipe(text);
        }
        self.act(act);
    }
}

impl<P: Program> CompositorHandler for State<P> {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        if let Some(index) = self.find(surface) {
            if self.shown[index].fraction.is_none() {
                self.rescale(index, f64::from(factor.max(1)));
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        if let Some(index) = self.find(surface) {
            self.shown[index].waiting = false;
            self.draw(index);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        _: &WlOutput,
    ) {
        let layer = self
            .find(surface)
            .is_some_and(|index| matches!(self.shown[index].kind, Kind::Layer(_)));
        if layer {
            std::thread::spawn(|| {
                if let Ok(mut sway) = Sway::connect() {
                    let _ = sway.run(NUDGE);
                }
            });
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}

impl<P: Program> OutputHandler for State<P> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.rebuild(None);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.rebuild(None);
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.rebuild(Some(&output));
    }
}

impl<P: Program> LayerShellHandler for State<P> {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.shown
            .retain(|shown| shown.kind.surface() != layer.wl_surface());
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(index) = self.find(layer.wl_surface()) {
            self.configured(index, configure.new_size);
        }
    }
}

impl<P: Program> SessionLockHandler for State<P> {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.locked = true;
        let act = self.program.locked();
        self.act(act);
        self.unlock();
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.failure = Some(String::from(if self.locked {
            "the compositor ended the lock"
        } else {
            "the compositor didn't lock the session"
        }));
        self.shown.clear();
        self.lock = None;
        self.quit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        if let Some(index) = self.find(surface.wl_surface()) {
            self.configured(index, configure.new_size);
        }
    }
}

impl<P: Program> SeatHandler for State<P> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let keyboard = self.keyboards.iter().any(|(each, _)| *each == seat);
        if capability == Capability::Keyboard && !keyboard {
            match self.seats.get_keyboard(qh, &seat, None) {
                Ok(keyboard) => self.keyboards.push((seat.clone(), keyboard)),
                Err(error) => log::warn(format_args!("no keys can be read: {error}")),
            }
        }
        let pointer = self.pointers.iter().any(|(each, _, _)| *each == seat);
        if capability == Capability::Pointer && !pointer {
            match self.seats.get_pointer(qh, &seat) {
                Ok(pointer) => {
                    let shape = self
                        .cursors
                        .as_ref()
                        .map(|cursors| cursors.get_shape_device(&pointer, qh));
                    self.pointers.push((seat, pointer, shape));
                }
                Err(error) => log::warn(format_args!("no pointer can be read: {error}")),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            self.drop_keyboard(&seat);
        }
        if capability == Capability::Pointer {
            self.drop_pointer(&seat);
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.drop_keyboard(&seat);
        self.drop_pointer(&seat);
    }
}

impl<P: Program> KeyboardHandler for State<P> {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.focused(surface, true);
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
    ) {
        self.stop_repeat();
        self.focused(surface, false);
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.press(keyboard, event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let held = self.repeating.as_ref().is_some_and(|repeating| {
            repeating.keyboard == *keyboard && repeating.event.raw_code == event.raw_code
        });
        if held {
            self.stop_repeat();
        }
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat = match info {
            RepeatInfo::Repeat { rate, delay } => Some((
                Duration::from_millis(u64::from(delay)),
                Duration::from_micros(1_000_000 / u64::from(rate.get())),
            )),
            RepeatInfo::Disable => None,
        };
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        held: Held,
        _: u32,
    ) {
        let modifiers = Modifiers {
            ctrl: held.ctrl,
            alt: held.alt,
            shift: held.shift,
            logo: held.logo,
            caps_lock: held.caps_lock,
            num_lock: held.num_lock,
        };
        if modifiers != self.modifiers {
            self.modifiers = modifiers;
            let act = self.program.input(&Input::Modifiers(modifiers));
            self.act(act);
        }
    }
}

impl<P: Program> PointerHandler for State<P> {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if let PointerEventKind::Enter { serial } = event.kind {
                let shown = self
                    .find(&event.surface)
                    .is_none_or(|index| self.shown[index].pointer);
                self.point(pointer, serial, shown);
            }
            let Some(index) = self.find(&event.surface) else {
                continue;
            };
            let place = self.shown[index].place.clone();
            let (x, y) = event.position;
            let input = match &event.kind {
                PointerEventKind::Enter { .. } => Input::Enter { place, x, y },
                PointerEventKind::Leave { .. } => Input::Leave { place },
                PointerEventKind::Motion { .. } => Input::Motion { place, x, y },
                PointerEventKind::Press { button, .. } => Input::Press {
                    place,
                    button: *button,
                    x,
                    y,
                },
                PointerEventKind::Release { button, .. } => Input::Release {
                    place,
                    button: *button,
                    x,
                    y,
                },
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => Input::Scroll {
                    place,
                    x: horizontal.absolute,
                    y: vertical.absolute,
                },
            };
            let act = self.program.input(&input);
            self.act(act);
        }
    }
}

impl<P: Program> ShmHandler for State<P> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl<P: Program> ProvidesRegistryState for State<P> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers!(OutputState, SeatState);
}

impl<P: Program> Dispatch<WpFractionalScaleV1, WlSurface> for State<P> {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface: &WlSurface,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if let Some(index) = state.find(surface) {
                state.rescale(index, f64::from(scale) / 120.0);
            }
        }
    }
}

delegate_noop!(@<P: Program> State<P>: WpFractionalScaleManagerV1);
delegate_noop!(@<P: Program> State<P>: WpViewporter);
delegate_noop!(@<P: Program> State<P>: WpViewport);
delegate_compositor!(@<P: Program> State<P>);
delegate_output!(@<P: Program> State<P>);
delegate_shm!(@<P: Program> State<P>);
delegate_seat!(@<P: Program> State<P>);
delegate_keyboard!(@<P: Program> State<P>);
delegate_pointer!(@<P: Program> State<P>);
delegate_layer!(@<P: Program> State<P>);
delegate_session_lock!(@<P: Program> State<P>);
delegate_registry!(@<P: Program> State<P>);
