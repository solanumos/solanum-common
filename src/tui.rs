use std::env;
use std::io::{self, IsTerminal, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Duration;

use crossterm::event::{self, Event as Input, KeyCode, KeyEvent, KeyEventKind};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::events;
use crate::words::t;

const LEAVE: &[u8] = b"\x1b[?1049l\x1b[?25h";

static ACTIVE: AtomicBool = AtomicBool::new(false);
static SAVED: OnceLock<libc::termios> = OnceLock::new();

pub struct Screen {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

pub fn usable() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb")
}

fn cut(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_string();
    }
    let kept: String = text.chars().take(room.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let mut line = String::new();
        for word in raw.split(' ') {
            let room = line.chars().count();
            let size = word.chars().count();
            if room > 0 && room + 1 + size > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            while line.chars().count() > width {
                let rest: String = line.chars().skip(width).collect();
                lines.push(line.chars().take(width).collect());
                line = rest;
            }
        }
        lines.push(line);
    }
    lines
}

fn dim(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::DIM))
}

fn bold(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::BOLD))
}

fn hints(pairs: &[String]) -> Line<'static> {
    Line::from(dim(pairs.join(" · ")))
}

fn restore() {
    let _ = terminal::disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
}

extern "C" fn ended(signal: libc::c_int) {
    if ACTIVE.load(Ordering::SeqCst) {
        if let Some(saved) = SAVED.get() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, saved) };
        }
        unsafe { libc::write(libc::STDOUT_FILENO, LEAVE.as_ptr().cast(), LEAVE.len()) };
    }
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

fn guarded() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut saved) } == 0 {
            let _ = SAVED.set(saved);
        }
        let handler = ended as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
            unsafe { libc::signal(signal, handler) };
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            before(info);
        }));
    });
}

impl Screen {
    pub fn start() -> io::Result<Screen> {
        guarded();
        terminal::enable_raw_mode()?;
        ACTIVE.store(true, Ordering::SeqCst);
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen, cursor::Hide) {
            restore();
            return Err(error);
        }
        let mut terminal = match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => terminal,
            Err(error) => {
                restore();
                return Err(error);
            }
        };
        let _ = terminal.clear();
        Ok(Screen { terminal })
    }

    fn paint(
        &mut self,
        lines: impl FnOnce(ratatui::layout::Rect) -> Vec<Line<'static>>,
    ) -> io::Result<()> {
        self.terminal.draw(|frame| {
            let area = frame.area();
            let mut lines = lines(area);
            for span in lines.iter_mut().flat_map(|line| line.spans.iter_mut()) {
                if span.content.chars().any(char::is_control) {
                    span.content = events::clean(&span.content).into_owned().into();
                }
            }
            frame.render_widget(Paragraph::new(lines), area);
        })?;
        Ok(())
    }

    fn key(&mut self, wait: Option<Duration>) -> io::Result<Option<KeyEvent>> {
        if let Some(wait) = wait {
            if !event::poll(wait)? {
                return Ok(None);
            }
        }
        match event::read()? {
            Input::Key(key) if key.kind != KeyEventKind::Release => Ok(Some(key)),
            _ => Ok(None),
        }
    }

    pub fn view(&mut self, title: &str, lines: &[String]) -> io::Result<()> {
        let mut top = 0usize;
        loop {
            let size = self.terminal.size()?;
            let width = size.width as usize;
            let room = (size.height as usize).saturating_sub(3).max(1);
            let all: Vec<String> = lines.iter().flat_map(|line| wrapped(line, width)).collect();
            let last = all.len().saturating_sub(room);
            top = top.min(last);
            let keys = vec![
                format!("{} {}", "Up Down", t("scroll", &[])),
                format!("Enter Esc {}", t("close", &[])),
            ];
            self.paint(|_| {
                let mut shown = vec![Line::from(bold(cut(title, width))), Line::default()];
                shown.extend(
                    all[top..(top + room).min(all.len())]
                        .iter()
                        .cloned()
                        .map(Line::from),
                );
                shown.extend((shown.len()..room + 2).map(|_| Line::default()));
                shown.push(hints(&keys));
                shown
            })?;
            let Some(key) = self.key(None)? else {
                continue;
            };
            match key.code {
                KeyCode::Up => top = top.saturating_sub(1),
                KeyCode::Down => top = (top + 1).min(last),
                KeyCode::PageUp => top = top.saturating_sub(room),
                KeyCode::PageDown | KeyCode::Char(' ') => top = (top + room).min(last),
                KeyCode::Home => top = 0,
                KeyCode::End => top = last,
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                _ => {}
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
        restore();
    }
}
