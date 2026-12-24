use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::marker::PhantomData;
use std::sync::OnceLock;

use crate::sway::Rect;
use crate::theme::{Colour, Theme};

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
const GRID: f64 = 11.0;
const MOST: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Display,
    Body,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Quarter,
    Half,
    Step(u8),
}

impl Tone {
    fn level(self) -> u8 {
        match self {
            Tone::Quarter => 4,
            Tone::Half => 8,
            Tone::Step(step) => step.min(16),
        }
    }
}

impl Face {
    fn family(self) -> &'static str {
        static FAMILIES: OnceLock<[String; 3]> = OnceLock::new();
        let families = FAMILIES.get_or_init(|| {
            let theme = Theme::current();
            let standard = Theme::default();
            ["display", "body", "code"].map(|key| {
                theme
                    .value(key)
                    .or(standard.value(key))
                    .unwrap_or("monospace")
                    .to_string()
            })
        });
        &families[self as usize]
    }
}

pub struct Canvas<'a> {
    context: cairo::Context,
    surface: cairo::ImageSurface,
    data: *mut u8,
    stride: usize,
    columns: i32,
    rows: i32,
    width: i32,
    height: i32,
    scale: f64,
    layouts: RefCell<HashMap<(Face, u32), HashMap<String, pango::Layout>>>,
    borrow: PhantomData<&'a mut [u8]>,
}

fn failed(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn sane(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn device(length: i32, scale: f64) -> i32 {
    (f64::from(length) * scale).round() as i32
}

impl<'a> Canvas<'a> {
    pub fn pixels(width: i32, height: i32, scale: f64) -> (i32, i32) {
        let scale = sane(scale);
        (device(width, scale), device(height, scale))
    }

    pub fn new(
        pixels: &'a mut [u8],
        width: i32,
        height: i32,
        scale: f64,
    ) -> io::Result<Canvas<'a>> {
        let scale = sane(scale);
        let (columns, rows) = Canvas::pixels(width, height, scale);
        if columns <= 0 || rows <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a canvas of {width}×{height} has no pixels"),
            ));
        }
        let stride = cairo::Format::ARgb32
            .stride_for_width(columns as u32)
            .map_err(failed)?;
        let need = usize::try_from(stride)
            .ok()
            .and_then(|stride| stride.checked_mul(rows as usize))
            .filter(|need| *need <= pixels.len())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "{columns}×{rows} pixels don't fit in {} bytes",
                        pixels.len()
                    ),
                )
            })?;
        let data = pixels[..need].as_mut_ptr();
        let surface = unsafe {
            cairo::ImageSurface::create_for_data_unsafe(
                data,
                cairo::Format::ARgb32,
                columns,
                rows,
                stride,
            )
        }
        .map_err(failed)?;
        let context = cairo::Context::new(&surface).map_err(failed)?;
        context.set_antialias(cairo::Antialias::None);
        Ok(Canvas {
            context,
            surface,
            data,
            stride: stride as usize,
            columns,
            rows,
            width,
            height,
            scale,
            layouts: RefCell::default(),
            borrow: PhantomData,
        })
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    pub fn clear(&mut self) {
        self.context.set_operator(cairo::Operator::Clear);
        let _ = self.context.paint();
        self.context.set_operator(cairo::Operator::Over);
    }

    pub fn fill(&mut self, colour: Colour) {
        self.source(colour);
        self.context.set_operator(cairo::Operator::Source);
        let _ = self.context.paint();
        self.context.set_operator(cairo::Operator::Over);
    }

    pub fn rect(&mut self, area: Rect, colour: Colour) {
        let (left, top, right, bottom) = self.device(area);
        if left < right && top < bottom {
            self.source(colour);
            self.context
                .rectangle(left, top, right - left, bottom - top);
            let _ = self.context.fill();
        }
    }

    pub fn frame(&mut self, area: Rect, line: i32, colour: Colour) {
        let (left, top, right, bottom) = self.device(area);
        if line <= 0 || left >= right || top >= bottom {
            return;
        }
        let thick = (f64::from(line) * self.scale).round().max(1.0);
        let (width, height) = (right - left, bottom - top);
        self.source(colour);
        if 2.0 * thick >= width || 2.0 * thick >= height {
            self.context.rectangle(left, top, width, height);
        } else {
            self.context.rectangle(left, top, width, thick);
            self.context.rectangle(left, bottom - thick, width, thick);
            self.context
                .rectangle(left, top + thick, thick, height - 2.0 * thick);
            self.context
                .rectangle(right - thick, top + thick, thick, height - 2.0 * thick);
        }
        let _ = self.context.fill();
    }

    pub fn dither(&mut self, area: Rect, tone: Tone, dot: i32, colour: Colour) {
        let level = tone.level();
        let (left, top, right, bottom) = self.device(area);
        let clip = |low: f64, high: f64, most: i32| {
            let most = f64::from(most);
            (
                low.clamp(0.0, most) as usize,
                high.clamp(0.0, most) as usize,
            )
        };
        let (left, right) = clip(left, right, self.columns);
        let (top, bottom) = clip(top, bottom, self.rows);
        if level == 0 || dot <= 0 || left >= right || top >= bottom {
            return;
        }
        let size = (f64::from(dot) * self.scale).round().max(1.0) as usize;
        let cell = |pixel: usize| pixel / size % 4;
        let columns: Vec<usize> = (left..right).map(cell).collect();
        let value = u32::from_be_bytes([0xFF, colour.r, colour.g, colour.b]).to_ne_bytes();
        self.surface.flush();
        let data =
            unsafe { std::slice::from_raw_parts_mut(self.data, self.stride * self.rows as usize) };
        for y in top..bottom {
            let ramp = BAYER[cell(y)];
            let row = &mut data[y * self.stride..];
            for (x, column) in (left..right).zip(&columns) {
                if ramp[*column] < level {
                    row[x * 4..x * 4 + 4].copy_from_slice(&value);
                }
            }
        }
        self.surface.mark_dirty();
    }

    pub fn text(
        &mut self,
        face: Face,
        size: u32,
        x: i32,
        y: i32,
        text: &str,
        colour: Colour,
    ) -> Rect {
        let layout = self.layout(face, size, text);
        self.source(colour);
        self.context.move_to(self.snap(x), self.snap(y));
        pangocairo::functions::show_layout(&self.context, &layout);
        let (width, height) = self.logical(&layout);
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub fn measure(&self, face: Face, size: u32, text: &str) -> (i32, i32) {
        self.logical(&self.layout(face, size, text))
    }

    fn layout(&self, face: Face, size: u32, text: &str) -> pango::Layout {
        let mut layouts = self.layouts.borrow_mut();
        let known = layouts.entry((face, size)).or_default();
        if let Some(layout) = known.get(text) {
            return layout.clone();
        }
        let layout = self.blank(face, size);
        layout.set_text(text);
        if known.len() < MOST {
            known.insert(text.to_string(), layout.clone());
        }
        layout
    }

    fn blank(&self, face: Face, size: u32) -> pango::Layout {
        let layout = pangocairo::functions::create_layout(&self.context);
        if let Ok(mut options) = cairo::FontOptions::new() {
            let pixel = face == Face::Display;
            options.set_hint_metrics(cairo::HintMetrics::On);
            options.set_antialias(if pixel {
                cairo::Antialias::None
            } else {
                cairo::Antialias::Gray
            });
            options.set_hint_style(if pixel {
                cairo::HintStyle::None
            } else {
                cairo::HintStyle::Slight
            });
            pangocairo::functions::context_set_font_options(&layout.context(), Some(&options));
            layout.context_changed();
        }
        let pixels = f64::from(size) * self.scale;
        let pixels = match face {
            Face::Display => (pixels / GRID).round().max(1.0) * GRID,
            Face::Body | Face::Code => pixels.round().max(1.0),
        };
        let mut description = pango::FontDescription::new();
        description.set_family(face.family());
        description.set_absolute_size(pixels * f64::from(pango::SCALE));
        layout.set_font_description(Some(&description));
        layout
    }

    fn logical(&self, layout: &pango::Layout) -> (i32, i32) {
        let (width, height) = layout.pixel_size();
        (
            (f64::from(width) / self.scale).ceil() as i32,
            (f64::from(height) / self.scale).ceil() as i32,
        )
    }

    fn snap(&self, value: i32) -> f64 {
        (f64::from(value) * self.scale).round()
    }

    fn device(&self, area: Rect) -> (f64, f64, f64, f64) {
        (
            self.snap(area.x),
            self.snap(area.y),
            self.snap(area.x.saturating_add(area.width)),
            self.snap(area.y.saturating_add(area.height)),
        )
    }

    fn source(&self, colour: Colour) {
        self.context.set_source_rgb(
            f64::from(colour.r) / 255.0,
            f64::from(colour.g) / 255.0,
            f64::from(colour.b) / 255.0,
        );
    }
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        self.surface.flush();
        self.surface.finish();
    }
}
