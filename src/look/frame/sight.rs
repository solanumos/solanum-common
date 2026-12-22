use gtk::glib;
use gtk::prelude::*;
use gtk4 as gtk;

use super::Frame;
use crate::look::Weakly;
use crate::look::row::Row;
use crate::look::slide::{Span, Stops};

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

    pub(super) fn held(&self) -> Option<Row> {
        let focus = self.focused()?;
        focus.ancestor(Row::static_type()).and_downcast::<Row>()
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
        let held = self.held().and_then(|row| sheet.span(&row));
        Stops { at, held }
    }

    pub(super) fn follow(&self) {
        if let Some(row) = self.held() {
            self.see(&row, self.inner.stepping.get());
            return;
        }
        let focus = self.focused();
        let focus = focus.filter(|focus| focus.is_ancestor(&self.inner.sections));
        let sheet = self.inner.sheet.as_ref().zip(focus);
        let own = sheet.and_then(|(sheet, focus)| Some((sheet, sheet.span(&focus)?)));
        if let Some((sheet, own)) = own {
            sheet.show(own, own);
        }
    }

    pub(super) fn see(&self, row: &Row, around: bool) {
        let sheet = self.inner.sheet.as_ref();
        let Some((sheet, own)) = sheet.and_then(|sheet| Some((sheet, sheet.span(row)?))) else {
            return;
        };
        if !around {
            sheet.show(own, own);
            return;
        }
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
