use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

use super::Frame;
use crate::look::Weakly;
use crate::look::row::Row;
use crate::look::slide::{Slide, Span, Stops};

const AIR: f64 = 24.0;
const NEAR: f64 = 8.0;

impl Frame {
    pub(super) fn shown(&self) -> Vec<Row> {
        let pages = self.inner.pages.borrow();
        let shown = pages.iter().filter(|page| page.0.section.get_visible());
        let rows = shown.flat_map(|page| page.rows());
        rows.filter(|row| row.get_visible() && row.is_child_visible())
            .collect()
    }

    pub(super) fn stepped(&self) {
        self.inner.stepping.set(true);
        let frame = self.weak();
        glib::idle_add_local_once(move || frame.with(|frame| frame.inner.stepping.set(false)));
    }

    fn above(&self, row: &Row) -> Option<f64> {
        let sheet = self.inner.sheet.as_ref()?;
        let (top, _) = sheet.span(&row.crown()?)?;
        Some((top - AIR).max(0.0))
    }

    pub(super) fn stops(&self) -> Stops {
        let Some(sheet) = &self.inner.sheet else {
            return Stops::default();
        };
        let mut at = Vec::new();
        for row in self.shown() {
            let own = sheet.span(&row).filter(|_| !row.heads());
            at.extend(self.above(&row));
            at.extend(own.map(|(top, _)| top));
        }
        for page in self.inner.pages.borrow().iter() {
            let first = page.0.extras.first_child();
            let first = first.filter(|_| page.0.extras.is_mapped());
            let parts = std::iter::successors(first, |part| part.next_sibling());
            at.extend(parts.filter_map(|part| Some(sheet.span(&part)?.0 - NEAR)));
        }
        let held = self.kept(sheet);
        Stops { at, held }
    }

    fn within(&self) -> Option<gtk::Widget> {
        let own = self.inner.sections.native();
        let mut focus = self.focused().filter(WidgetExt::is_mapped)?;
        while focus.native() != own {
            focus = focus.native()?.upcast::<gtk::Widget>().parent()?;
        }
        focus.is_ancestor(&self.inner.sections).then_some(focus)
    }

    fn kept(&self, sheet: &Slide) -> Option<Span> {
        let focus = self.within()?;
        let low = sheet.view().vadjustment().page_size() / 3.0;
        let row = focus.ancestor(Row::static_type());
        let row = row.and_then(|row| sheet.span(&row));
        let row = row.filter(|(top, end)| end - top <= low);
        let air = if focus.is::<Row>() { 0.0 } else { NEAR };
        row.or_else(|| {
            let (top, end) = sheet.span(&focus)?;
            Some((top - air, end + air))
        })
    }

    pub(super) fn follow(&self) {
        let row = self.focused().and_downcast::<Row>();
        if let Some(row) = row.filter(|_| self.inner.stepping.get()) {
            self.see(&row);
            return;
        }
        let sheet = self.inner.sheet.as_ref();
        let own = sheet.and_then(|sheet| Some((sheet, self.kept(sheet)?)));
        if let Some((sheet, own)) = own {
            sheet.show(own, own);
        }
    }

    pub(super) fn see(&self, row: &Row) {
        let sheet = self.inner.sheet.as_ref();
        let Some((sheet, own)) = sheet.and_then(|sheet| Some((sheet, sheet.span(row)?))) else {
            return;
        };
        let rows = self.shown();
        let at = rows.iter().position(|each| each == row);
        let near = |way: isize| -> Option<Span> {
            let next = at.and_then(|at| at.checked_add_signed(way))?;
            sheet.span(rows.get(next)?)
        };
        let before = near(-1).map_or(0.0, |(top, _)| top);
        let low = self.above(row).unwrap_or(before).max(before);
        let high = near(1).map_or(f64::MAX, |(_, end)| end);
        sheet.see((low.min(own.0), high), own);
    }
}
