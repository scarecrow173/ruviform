//! Pixel mapping uses actual shaped advances. No window-global text or
//! candidate geometry, no assumptions about fixed-width fonts.
use super::super::ViewPalette;
use super::{App, Bounds, Pixels, Point, Presentation, Range, Window, px};
use gpui::{LineLayout, ShapedLine, Size, TextRun, fill, point, size};
use std::sync::Arc;

struct Row {
    bytes: Range<usize>,
    layout: Arc<LineLayout>,
    top: Pixels,
}
impl Row {
    fn x(&self, i: usize) -> Pixels {
        self.layout
            .x_for_index(i.clamp(self.bytes.start, self.bytes.end) - self.bytes.start)
    }
    fn overlaps(&self, r: &Range<usize>) -> bool {
        r.end > self.bytes.start && r.start < self.bytes.end
    }
}
struct Geometry {
    frame: Bounds<Pixels>,
    window: Size<Pixels>,
    scale: u32,
    rows: Vec<Row>,
    line: Pixels,
}
#[derive(Default)]
pub(super) struct Viewport {
    geometry: Option<Geometry>,
    offset: Point<Pixels>,
    follow: bool,
}

impl Viewport {
    #[cfg(feature = "real-scenario")]
    pub(super) fn painted(&self) -> bool {
        self.geometry.is_some()
    }
    pub(super) fn invalidate(&mut self) {
        self.geometry = None;
        self.follow = true;
    }
    pub(super) fn scroll(&mut self, delta: Point<Pixels>) {
        self.offset -= delta;
        self.follow = false;
        self.geometry = None;
    }
    fn get(&self, w: &Window) -> Option<&Geometry> {
        self.geometry
            .as_ref()
            .filter(|g| g.window == w.viewport_size() && g.scale == w.scale_factor().to_bits())
    }
    pub(super) fn byte_at(&self, p: Point<Pixels>, w: &Window) -> Option<usize> {
        let g = self.get(w)?;
        if !g.frame.contains(&p) {
            return None;
        }
        let local = p - g.frame.origin + self.offset;
        let r = g.rows.iter().rev().find(|r| local.y >= r.top)?;
        let index = r.layout.closest_index_for_x(local.x.max(px(0.0)));
        Some(r.bytes.start + index.min(r.bytes.len()))
    }
    pub(super) fn bounds(&self, bytes: Range<usize>, w: &Window) -> Option<Bounds<Pixels>> {
        let g = self.get(w)?;
        let row = g.rows.iter().find(|r| bytes.start <= r.bytes.end)?;
        let left = row.x(bytes.start);
        let width = (row.x(bytes.end) - left).max(px(1.));
        let rect = Bounds::new(
            g.frame.origin + point(left, row.top) - self.offset,
            size(width, g.line),
        );
        g.frame.intersects(&rect).then(|| g.frame.intersect(&rect))
    }
    fn reveal(offset: Pixels, caret: Pixels, viewport: Pixels, extent: Pixels) -> Pixels {
        caret.min(offset.max(caret + extent - viewport)).max(px(0.))
    }
    pub(super) fn draw(
        &mut self,
        p: &Presentation<'_>,
        frame: Bounds<Pixels>,
        palette: &ViewPalette,
        focused: bool,
        w: &mut Window,
        cx: &mut App,
    ) {
        let line = w.line_height().max(px(1.));
        let mut top = px(0.);
        let mut width = frame.size.width;
        let mut start = 0;
        let mut rows = Vec::new();
        let mut shaped = Vec::new();
        for text in p.text.split('\n') {
            let glyphs = shape(text, palette, w);
            width = width.max(glyphs.width + px(1.));
            let row = Row {
                bytes: start..start + text.len(),
                layout: Arc::clone(&glyphs),
                top,
            };
            if self.follow && (row.bytes.start..=row.bytes.end).contains(&p.selection.head) {
                self.offset.x = Self::reveal(
                    self.offset.x,
                    row.x(p.selection.head),
                    frame.size.width,
                    px(1.),
                );
                self.offset.y = Self::reveal(self.offset.y, top, frame.size.height, line);
            }
            start = row.bytes.end + 1;
            top += line;
            rows.push(row);
            shaped.push(glyphs);
        }
        self.follow = false;
        self.offset.x = self.offset.x.clamp(px(0.), width - frame.size.width);
        self.offset.y = self
            .offset
            .y
            .clamp(px(0.), (top - frame.size.height).max(px(0.)));
        for (row, glyphs) in rows.iter().zip(shaped) {
            let origin = frame.origin + point(px(0.), row.top) - self.offset;
            if origin.y + line <= frame.top() || origin.y >= frame.bottom() {
                continue;
            }
            let selection = p.selection.range();
            let rect = |r: &Range<usize>, y: Pixels, h: Pixels| {
                let x = row.x(r.start);
                Bounds::new(
                    origin + point(x, y),
                    size((row.x(r.end) - x).max(px(1.)), h),
                )
            };
            if !selection.is_empty() && row.overlaps(&selection) {
                w.paint_quad(fill(
                    rect(&selection, px(0.), line),
                    palette.accent.opacity(0.32),
                ));
            }
            if glyphs
                .paint(origin, line, gpui::TextAlign::Left, None, w, cx)
                .is_err()
            {
                self.geometry = None;
                return;
            }
            if let Some(mark) = &p.marked
                && row.overlaps(mark)
            {
                w.paint_quad(fill(rect(mark, line - px(1.), px(1.)), palette.accent));
            }
            let caret = p.selection.head;
            if focused && (row.bytes.start..=row.bytes.end).contains(&caret) {
                w.paint_quad(fill(rect(&(caret..caret), px(0.), line), palette.accent));
            }
        }
        self.geometry = Some(Geometry {
            frame,
            rows,
            line,
            window: w.viewport_size(),
            scale: w.scale_factor().to_bits(),
        });
    }
}

fn shape(text: &str, palette: &ViewPalette, w: &Window) -> ShapedLine {
    let style = w.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: palette.text_primary,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = style.font_size.to_pixels(w.rem_size());
    w.text_system()
        .shape_line(text.to_owned().into(), font_size, &[run], None)
}

#[test]
fn page_scroll_uses_the_same_canvas_until_repaint() {
    use super::{ComponentKey, PaintedBoundsStore, ScrollDelta, area_scroll_delta};

    let key = ComponentKey::from("body");
    let mut bounds = PaintedBoundsStore::default();
    let mut viewport = Viewport::default();
    let pages = ScrollDelta::Pages(point(-0.5, -1.0));
    assert_eq!(area_scroll_delta(&bounds, &key, pages, px(16.)), None);
    for (delta, expected) in [
        (ScrollDelta::Lines(point(1., -2.)), point(px(16.), px(-32.))),
        (
            ScrollDelta::Pixels(point(px(3.), px(-5.))),
            point(px(3.), px(-5.)),
        ),
    ] {
        assert_eq!(
            area_scroll_delta(&bounds, &key, delta, px(16.)),
            Some(expected)
        );
    }
    bounds.note_rendered(&key);
    bounds.record(
        &key,
        Bounds::new(point(px(30.), px(40.)), size(px(240.), px(80.))),
    );
    for _ in 0..2 {
        viewport.scroll(area_scroll_delta(&bounds, &key, pages, px(16.)).unwrap());
    }
    assert_eq!(viewport.offset, point(px(240.), px(160.)));
}
