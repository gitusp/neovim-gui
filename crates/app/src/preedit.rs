//! The IME preedit, drawn over the last frame (spec.md 「preedit」). nvim never sees the preedit, so
//! unicode-width decides how many cells each character takes, not the grid's wide cells.

use neovim_gui_core::scale;
use neovim_gui_core::ui::{CursorShape, Ui};
use unicode_width::UnicodeWidthChar;

use crate::frame::{Cell, Glyphs, Instance, Metrics, Style, cursor_rect, glyph, text};

/// The marked text that the input method has not committed yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Preedit {
    pub text: String,
    /// The input method's cursor in `text`, in UTF-16 units.
    pub cursor_utf16: usize,
}

/// What the preedit takes from the last frame built from a flush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// The cursor's cell, where the preedit starts unless it moves left.
    cursor: (u16, u16),
    size: (u16, u16),
    /// The default foreground and background.
    colors: (u32, u32),
    shape: CursorShape,
    busy: bool,
    /// The run the cursor is on, if any.
    run: Option<RunCursor>,
}

/// The cursor's span on a run (spec.md 「並びの上のカーソル」).
#[derive(Clone, Copy, Debug, PartialEq)]
struct RunCursor {
    /// The run's row of characters and its first column.
    row: u16,
    col: u16,
    percent: u16,
    reserved: bool,
    /// The span in pixels from the run's left edge.
    left: u32,
    right: u32,
}

impl Anchor {
    /// What the preedit takes from the frame built from `ui`, whose runs `layout` holds.
    pub fn of(ui: &Ui, layout: &scale::Layout) -> Anchor {
        let (fg, bg, _) = ui.default_colors();
        let run = layout.cursor.map(|span| {
            let run = &layout.runs[span.run];
            RunCursor {
                row: run.row,
                col: run.col,
                percent: run.percent,
                reserved: run.reserved,
                left: span.left,
                right: span.right,
            }
        });
        Anchor {
            cursor: ui.cursor(),
            size: ui.size(),
            colors: (fg, bg),
            shape: ui.cursor_shape(),
            busy: ui.busy(),
            run,
        }
    }
}

impl RunCursor {
    /// The cursor's span over the run's two rows, in pixels.
    fn span(&self, metrics: &Metrics) -> [f32; 4] {
        let [x, y, _, height] = Cell::at(metrics, self.row, self.col).rect(false);
        let left = x + self.left as f32;
        [
            left,
            y - height,
            (self.right - self.left) as f32,
            2.0 * height,
        ]
    }
}

/// The preedit at a run's scale g, from the left edge x0 of the cursor's span and over the run's
/// two rows (spec.md 「並びの上の preedit」).
struct Scaled {
    /// The preedit's cells, counted from 0.
    layout: Layout,
    /// The number of cells.
    n: u16,
    /// x0 − s, where s is how far the preedit moves left.
    start: f64,
    shift: f64,
    /// g × cell_width.
    step: f64,
    top: f32,
    height: f32,
    /// The grid's right edge.
    right: f32,
}

impl Scaled {
    fn new(preedit: &Preedit, anchor: &Anchor, run: &RunCursor, metrics: &Metrics) -> Scaled {
        let layout = layout(&preedit.text, preedit.cursor_utf16, 0, u16::MAX);
        let n = layout
            .pieces
            .last()
            .map_or(0, |piece| piece.col + piece.width);
        let [x0, top, _, height] = run.span(metrics);
        let x0 = f64::from(x0);
        let left = Cell::at(metrics, 0, 0).rect(false)[0];
        let right = Cell::at(metrics, 0, anchor.size.0).rect(false)[0];
        let step = f64::from(run.percent) * f64::from(metrics.cell.0) / 100.0;
        let over = x0 + step * (f64::from(n) + 1.0) - f64::from(right);
        let shift = over.max(0.0).min(x0 - f64::from(left));
        Scaled {
            layout,
            n,
            start: x0 - shift,
            shift,
            step,
            top,
            height,
            right,
        }
    }

    /// `at(c)`: the left edge of the preedit's cell c, rounded to a pixel.
    fn at(&self, c: u32) -> f32 {
        (self.start + self.step * f64::from(c)).round() as f32
    }

    /// The span of `width` cells from cell `c`, over the run's two rows.
    fn span(&self, c: u16, width: u16) -> [f32; 4] {
        let c = u32::from(c);
        let (x0, x1) = (self.at(c), self.at(c + u32::from(width)));
        [x0, self.top, x1 - x0, self.height]
    }

    /// Whether `span` ends inside the grid.
    fn fits(&self, [x, _, width, _]: [f32; 4]) -> bool {
        x + width <= self.right
    }
}

/// One cell of the preedit: a character and the zero-width characters after it.
#[derive(Debug, PartialEq)]
struct Piece {
    col: u16,
    /// 1 or 2 cells.
    width: u16,
    text: String,
}

#[derive(Debug, PartialEq)]
struct Layout {
    /// The pieces left of the grid's right edge.
    pieces: Vec<Piece>,
    /// The cursor's column, or None past the right edge.
    cursor: Option<u16>,
    /// The cell right of a preedit that moved left, painted so that the frame's cursor cannot
    /// show there.
    blank: Option<u16>,
}

/// Places `text` rightward from column `start` of a grid `cols` wide. If the preedit and the cell
/// right of it, where the end cursor goes, pass the right edge, the preedit moves left until that
/// cell is the last column, but not past column 0.
fn layout(text: &str, cursor_utf16: usize, start: u16, cols: u16) -> Layout {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut col = start;
    let mut cursor = None;
    let mut utf16 = 0;
    for c in text.chars() {
        let width = c.width().unwrap_or(0) as u16;
        match pieces.last_mut() {
            Some(last) if width == 0 => last.text.push(c),
            _ => {
                // A cursor inside a piece moves to the next one.
                if cursor.is_none() && utf16 >= cursor_utf16 {
                    cursor = Some(col);
                }
                let width = width.max(1);
                pieces.push(Piece {
                    col,
                    width,
                    text: c.to_string(),
                });
                col = col.saturating_add(width);
            }
        }
        utf16 += c.len_utf16();
    }
    let shift = col.saturating_add(1).saturating_sub(cols).min(start);
    for piece in &mut pieces {
        piece.col -= shift;
    }
    let (cursor, end) = (cursor.unwrap_or(col) - shift, col - shift);
    pieces.retain(|piece| u32::from(piece.col) + u32::from(piece.width) <= u32::from(cols));
    Layout {
        pieces,
        cursor: (cursor < cols).then_some(cursor),
        blank: (shift > 0 && end < cols).then_some(end),
    }
}

/// `preedit` laid out from the cursor's cell of the frame that `anchor` came from, or None if that
/// cell is outside the grid.
fn place(preedit: &Preedit, anchor: &Anchor) -> Option<Layout> {
    let (row, col) = anchor.cursor;
    let (cols, rows) = anchor.size;
    (row < rows && col < cols).then(|| layout(&preedit.text, preedit.cursor_utf16, col, cols))
}

/// The rect, in pixels, that firstRectForCharacterRange reports over the frame that `anchor` came
/// from: the preedit's first character, or the cursor without a preedit. On a run, the rect takes
/// the run's scale and two rows (spec.md 「NSTextInputClient」, 「並びの上の preedit」).
pub fn rect(preedit: Option<&Preedit>, anchor: &Anchor, metrics: &Metrics) -> [f32; 4] {
    let preedit = preedit.filter(|preedit| !preedit.text.is_empty());
    if let Some(run) = &anchor.run {
        match preedit {
            None => return run.span(metrics),
            Some(preedit) if run.reserved => {
                let scaled = Scaled::new(preedit, anchor, run, metrics);
                let first = &scaled.layout.pieces[0];
                return scaled.span(first.col, first.width);
            }
            Some(_) => {}
        }
    }
    let (row, col) = start(preedit, anchor);
    Cell::at(metrics, row, col).rect(false)
}

/// The cell of the preedit's first character over the frame that `anchor` came from, or the
/// frame's cursor's cell without a preedit (spec.md 「NSTextInputClient」).
fn start(preedit: Option<&Preedit>, anchor: &Anchor) -> (u16, u16) {
    let (row, col) = anchor.cursor;
    let first = preedit
        .and_then(|preedit| place(preedit, anchor))
        .and_then(|layout| layout.pieces.first().map(|piece| piece.col));
    (row, first.unwrap_or(col))
}

/// The preedit's instances over the frame that `anchor` came from, in the frame's order:
/// backgrounds, glyphs, underlines, then the cursor. On a run with a reserved row, the preedit
/// takes the run's scale.
pub fn overlay(
    preedit: &Preedit,
    anchor: &Anchor,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
) -> Vec<Instance> {
    if let Some(run) = anchor.run.filter(|run| run.reserved) {
        return overlay_scaled(preedit, anchor, &run, metrics, glyphs);
    }
    let Some(layout) = place(preedit, anchor) else {
        return Vec::new();
    };
    let row = anchor.cursor.0;
    let (fg, bg) = anchor.colors;
    let mut instances = Vec::new();
    // The frame drew its cursor on the run's span, not on the cursor's cell.
    if let Some(run) = &anchor.run {
        let [x, y, width, height] = run.span(metrics);
        let own_row = [x, y + height / 2.0, width, height / 2.0];
        instances.push(Instance::solid(own_row, bg));
    }
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for piece in &layout.pieces {
        let span = Cell::at(metrics, row, piece.col).rect(piece.width == 2);
        let [x, y, width, _] = span;
        instances.push(Instance::solid(span, bg));
        let regular = Style::regular(metrics);
        text(metrics, glyphs, &piece.text, regular, span, fg, &mut texts);
        let underline = [
            x,
            y + metrics.underline as f32,
            width,
            metrics.thickness as f32,
        ];
        lines.push(Instance::solid(underline, fg));
    }
    if let Some(col) = layout.blank {
        instances.push(Instance::solid(Cell::at(metrics, row, col).rect(false), bg));
    }
    instances.extend(texts);
    instances.extend(lines);
    let Some(col) = layout.cursor.filter(|_| !anchor.busy) else {
        return instances;
    };
    // Past the end, the cursor covers one grid cell and leaves its glyph unredrawn.
    let piece = layout.pieces.iter().find(|piece| piece.col == col);
    let wide = piece.is_some_and(|piece| piece.width == 2);
    let span = Cell::at(metrics, row, col).rect(wide);
    // The cursor swaps the preedit's colors.
    let cell = (metrics.cell.0 as f32, metrics.cell.1 as f32);
    instances.push(Instance::solid(cursor_rect(anchor.shape, span, cell), fg));
    if anchor.shape == CursorShape::Block
        && let Some(piece) = piece
    {
        let regular = Style::regular(metrics);
        text(
            metrics,
            glyphs,
            &piece.text,
            regular,
            span,
            bg,
            &mut instances,
        );
    }
    instances
}

/// The preedit at the scale of the run under the cursor, from the cursor's span and over the
/// run's two rows (spec.md 「並びの上の preedit」).
fn overlay_scaled(
    preedit: &Preedit,
    anchor: &Anchor,
    run: &RunCursor,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
) -> Vec<Instance> {
    let scaled = Scaled::new(preedit, anchor, run, metrics);
    let (fg, bg) = anchor.colors;
    let at = metrics.run_lines(run.percent);
    let style = Style {
        baseline: at.baseline,
        percent: run.percent,
        ..Style::regular(metrics)
    };
    let mut instances = Vec::new();
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for piece in &scaled.layout.pieces {
        let span = scaled.span(piece.col, piece.width);
        if !scaled.fits(span) {
            continue;
        }
        let [x, y, width, _] = span;
        instances.push(Instance::solid(span, bg));
        texts.extend(glyph(glyphs, &piece.text, style, span, fg));
        let underline = [x, y + at.underline as f32, width, at.thickness as f32];
        lines.push(Instance::solid(underline, fg));
    }
    if scaled.shift > 0.0 {
        instances.push(Instance::solid(scaled.span(scaled.n, 1), bg));
    }
    instances.extend(texts);
    instances.extend(lines);
    let Some(col) = scaled.layout.cursor.filter(|_| !anchor.busy) else {
        return instances;
    };
    let piece = scaled.layout.pieces.iter().find(|piece| piece.col == col);
    let span = scaled.span(col, piece.map_or(1, |piece| piece.width));
    if !scaled.fits(span) {
        return instances;
    }
    let cell = (metrics.cell.0 as f32, metrics.cell.1 as f32);
    instances.push(Instance::solid(cursor_rect(anchor.shape, span, cell), fg));
    if anchor.shape == CursorShape::Block
        && let Some(piece) = piece
    {
        instances.extend(glyph(glyphs, &piece.text, style, span, bg));
    }
    instances
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Drawn, Glyph, Kind, rgba};

    fn piece(col: u16, width: u16, text: &str) -> Piece {
        Piece {
            col,
            width,
            text: text.to_owned(),
        }
    }

    #[test]
    fn wide_characters_take_two_cells() {
        assert_eq!(
            layout("▽かa", 3, 2, 80),
            Layout {
                pieces: vec![piece(2, 1, "▽"), piece(3, 2, "か"), piece(5, 1, "a")],
                cursor: Some(6),
                blank: None,
            }
        );
    }

    #[test]
    fn zero_width_characters_join_the_cell_before_them() {
        // か + combining dakuten, then a variation selector after a.
        assert_eq!(
            layout("か\u{3099}a\u{fe0f}", 0, 0, 80).pieces,
            vec![piece(0, 2, "か\u{3099}"), piece(2, 1, "a\u{fe0f}")]
        );
        // With nothing before it, a zero-width character takes one cell.
        assert_eq!(
            layout("\u{3099}か", 0, 0, 80).pieces,
            vec![piece(0, 1, "\u{3099}"), piece(1, 2, "か")]
        );
    }

    #[test]
    fn the_cursor_sits_on_the_cell_that_starts_at_cursor_utf16() {
        let cursor = |text, at| layout(text, at, 10, 80).cursor;
        assert_eq!(cursor("▽かな", 0), Some(10));
        assert_eq!(cursor("▽かな", 1), Some(11));
        assert_eq!(cursor("▽かな", 2), Some(13));
        // At the end, the cursor goes right of the preedit.
        assert_eq!(cursor("▽かな", 3), Some(15));
        // Inside a surrogate pair or before a zero-width character, it moves to the next cell.
        assert_eq!(cursor("😀a", 1), Some(12));
        assert_eq!(cursor("か\u{3099}a", 1), Some(12));
    }

    #[test]
    fn a_preedit_that_passes_the_right_edge_moves_left_until_its_end_cursor_is_in_the_last_column()
    {
        // From the last column of a 10-column grid, as in issue #65.
        let from_the_edge = layout("かな", 2, 9, 10);
        assert_eq!(
            from_the_edge.pieces,
            vec![piece(5, 2, "か"), piece(7, 2, "な")]
        );
        assert_eq!(from_the_edge.cursor, Some(9));
        assert_eq!(layout("かな", 1, 9, 10).cursor, Some(7));
        // The preedit fits, and only its end cursor would pass the edge.
        assert_eq!(
            layout("かな", 2, 6, 10).pieces,
            vec![piece(5, 2, "か"), piece(7, 2, "な")]
        );
        // With room for the end cursor, the preedit stays at the cursor's cell.
        let fits = layout("かな", 2, 5, 10);
        assert_eq!(fits.pieces, vec![piece(5, 2, "か"), piece(7, 2, "な")]);
        assert_eq!(fits.cursor, Some(9));
    }

    #[test]
    fn a_preedit_wider_than_the_grid_starts_at_column_0_and_drops_what_passes_the_right_edge() {
        let letters: Vec<Piece> = ('a'..='i')
            .zip(0..)
            .map(|(c, col)| piece(col, 1, &c.to_string()))
            .collect();
        // か would span columns 9 and 10 of a 10-column grid.
        let wide = layout("abcdefghiかd", 11, 7, 10);
        assert_eq!(wide.pieces, letters);
        assert_eq!(wide.cursor, None);
        assert_eq!(layout("abcdefghiかd", 1, 7, 10).cursor, Some(1));
        // One cell narrower than the grid, the preedit leaves the last column to its end cursor.
        let narrower = layout("abcdefghi", 9, 7, 10);
        assert_eq!(narrower.pieces, letters);
        assert_eq!(narrower.cursor, Some(9));
    }

    const METRICS: Metrics = Metrics {
        cell: (10, 20),
        padding: 0.0,
        baseline: 15,
        underline: 17,
        strikethrough: 11,
        thickness: 1,
        box_line: 1,
    };

    const FG: u32 = 0xe0e0e0;
    const BG: u32 = 0x202020;

    /// Hands out a 6x14 image per text that advances by 10 pixels per cell it takes, times the
    /// percent. The atlas x is the percent.
    struct FakeGlyphs;

    impl Glyphs for FakeGlyphs {
        fn glyph(&mut self, text: &str, bold: bool, italic: bool, percent: u16) -> Option<Glyph> {
            assert!(!bold && !italic, "the preedit draws the regular face");
            let cells = text.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>();
            Some(Glyph {
                atlas: [f32::from(percent), 0.0, 6.0, 14.0],
                offset: (2, -12),
                advance: 10.0 * cells as f64 * f64::from(percent) / 100.0,
                color: false,
            })
        }

        fn drawn(&mut self, _shape: Drawn) -> Option<Glyph> {
            None
        }

        fn undercurl(&mut self) -> Option<Glyph> {
            unreachable!("the preedit has no undercurl")
        }
    }

    fn anchor(cursor: (u16, u16), shape: CursorShape) -> Anchor {
        Anchor {
            cursor,
            size: (8, 2),
            colors: (FG, BG),
            shape,
            busy: false,
            run: None,
        }
    }

    fn draw(text: &str, cursor_utf16: usize, anchor: &Anchor) -> Vec<(Kind, [f32; 4], [f32; 4])> {
        let preedit = Preedit {
            text: text.to_owned(),
            cursor_utf16,
        };
        overlay(&preedit, anchor, &METRICS, &mut FakeGlyphs)
            .iter()
            .map(|i| (i.kind, i.rect, i.color))
            .collect()
    }

    #[test]
    fn the_preedit_is_underlined_in_the_default_colors_with_the_cursor_inside() {
        let at = anchor((1, 2), CursorShape::Vertical(25));
        assert_eq!(
            draw("▽か", 1, &at),
            [
                (Kind::Solid, [20.0, 20.0, 10.0, 20.0], rgba(BG)),
                (Kind::Solid, [30.0, 20.0, 20.0, 20.0], rgba(BG)),
                (Kind::Mask, [22.0, 23.0, 6.0, 14.0], rgba(FG)),
                // か advances 20 over its two cells: the pen stays at the left edge.
                (Kind::Mask, [32.0, 23.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [20.0, 37.0, 10.0, 1.0], rgba(FG)),
                (Kind::Solid, [30.0, 37.0, 20.0, 1.0], rgba(FG)),
                // The vertical cursor before か, in the preedit's foreground.
                (Kind::Solid, [30.0, 20.0, 3.0, 20.0], rgba(FG)),
            ]
        );
    }

    #[test]
    fn a_block_cursor_covers_its_wide_cell_and_redraws_the_glyph() {
        let at = anchor((0, 0), CursorShape::Block);
        let cursor = &draw("▽か", 1, &at)[6..];
        assert_eq!(
            cursor,
            [
                (Kind::Solid, [10.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        // Right of the preedit, the block covers one grid cell and draws no glyph.
        let cursor = &draw("▽か", 2, &at)[6..];
        assert_eq!(cursor, [(Kind::Solid, [30.0, 0.0, 10.0, 20.0], rgba(FG))]);
    }

    #[test]
    fn a_preedit_moved_left_paints_the_cell_right_of_it_over_the_frames_cursor() {
        // From the last column of an 8-column grid, かな moves to columns 3 to 6. The cursor on か
        // leaves column 7, where the frame's cursor is, to the background.
        let at = anchor((0, 7), CursorShape::Block);
        assert_eq!(
            draw("かな", 0, &at),
            [
                (Kind::Solid, [30.0, 0.0, 20.0, 20.0], rgba(BG)),
                (Kind::Solid, [50.0, 0.0, 20.0, 20.0], rgba(BG)),
                (Kind::Solid, [70.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Mask, [52.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [30.0, 17.0, 20.0, 1.0], rgba(FG)),
                (Kind::Solid, [50.0, 17.0, 20.0, 1.0], rgba(FG)),
                (Kind::Solid, [30.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        let ends_before = |instances: Vec<(Kind, [f32; 4], [f32; 4])>, x: f32| {
            instances
                .iter()
                .all(|(_, [left, _, width, _], _)| left + width <= x)
        };
        // A preedit that stays at the cursor's cell leaves the cell right of it to the frame.
        let fits = draw("かな", 0, &anchor((0, 3), CursorShape::Block));
        assert!(ends_before(fits, 70.0));
        // As wide as the grid, the preedit has no cell right of it to paint.
        let full = draw("abcdefgh", 0, &anchor((0, 5), CursorShape::Block));
        assert!(ends_before(full, 80.0));
    }

    #[test]
    fn busy_or_an_outside_cursor_hides_what_it_should() {
        let busy = Anchor {
            busy: true,
            ..anchor((0, 0), CursorShape::Block)
        };
        assert_eq!(draw("a", 0, &busy).len(), 3, "no cursor while busy");
        assert!(draw("a", 0, &anchor((2, 0), CursorShape::Block)).is_empty());
        assert!(draw("a", 0, &anchor((0, 8), CursorShape::Block)).is_empty());
    }

    #[test]
    fn a_block_element_draws_as_rects_under_the_block_cursor_too() {
        let at = anchor((0, 0), CursorShape::Block);
        assert_eq!(
            draw("▐", 0, &at),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Solid, [5.0, 0.0, 5.0, 20.0], rgba(FG)),
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], rgba(FG)),
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(FG)),
                (Kind::Solid, [5.0, 0.0, 5.0, 20.0], rgba(BG)),
            ]
        );
    }

    #[test]
    fn a_box_drawing_character_draws_as_lines_under_the_block_cursor_too() {
        let at = anchor((0, 0), CursorShape::Block);
        assert_eq!(
            draw("╶", 0, &at),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Solid, [5.0, 10.0, 5.0, 1.0], rgba(FG)),
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], rgba(FG)),
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(FG)),
                (Kind::Solid, [5.0, 10.0, 5.0, 1.0], rgba(BG)),
            ]
        );
    }

    /// The frame's cursor on a 2x run "A B" on row 1 of the 8x2 grid, whose reserved row is row 0.
    /// The run starts at column 0, and the cursor's span is 40 to 50 pixels from there: right after
    /// B, as at the end of a heading in insert mode.
    fn on_run(shape: CursorShape, reserved: bool) -> Anchor {
        Anchor {
            run: Some(RunCursor {
                row: 1,
                col: 0,
                percent: 200,
                reserved,
                left: 40,
                right: 50,
            }),
            ..anchor((1, 4), shape)
        }
    }

    #[test]
    fn on_a_run_the_preedit_takes_its_scale_and_moves_left_until_the_end_cursor_fits() {
        // かa takes 3 cells at 2x, 20 pixels each. From x0 = 40, the end cursor would end at 120,
        // so s = 40 and at(c) = 20 × c. The run's rows are 0 to 40, its baseline is at 30, and
        // its underline is at round(2 × 17) = 34, 2 pixels thick.
        let at = on_run(CursorShape::Block, true);
        assert_eq!(
            draw("かa", 2, &at),
            [
                (Kind::Solid, [0.0, 0.0, 40.0, 40.0], rgba(BG)),
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(BG)),
                // The span right of the preedit hides the frame's cursor.
                (Kind::Solid, [60.0, 0.0, 20.0, 40.0], rgba(BG)),
                (Kind::Mask, [2.0, 18.0, 6.0, 14.0], rgba(FG)),
                (Kind::Mask, [42.0, 18.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [0.0, 34.0, 40.0, 2.0], rgba(FG)),
                (Kind::Solid, [40.0, 34.0, 20.0, 2.0], rgba(FG)),
                // The end cursor, one scaled cell wide, ends at the grid's right edge.
                (Kind::Solid, [60.0, 0.0, 20.0, 40.0], rgba(FG)),
            ]
        );
        // The block on a redraws it at 2x in the preedit's background.
        assert_eq!(
            draw("かa", 1, &at)[7..],
            [
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(FG)),
                (Kind::Mask, [42.0, 18.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        let preedit = Preedit {
            text: "かa".to_owned(),
            cursor_utf16: 2,
        };
        let atlas: Vec<_> = overlay(&preedit, &at, &METRICS, &mut FakeGlyphs)
            .iter()
            .filter(|i| i.kind == Kind::Mask)
            .map(|i| i.atlas[0])
            .collect();
        assert_eq!(atlas, [200.0, 200.0], "the glyphs are at 200 percent");
    }

    #[test]
    fn a_scaled_preedit_that_fits_stays_at_the_cursor_and_a_bar_is_two_rows_tall() {
        // a ends at 40 + 20 and its end cursor at 80, the grid's right edge, so s = 0.
        let at = on_run(CursorShape::Vertical(25), true);
        assert_eq!(
            draw("a", 1, &at),
            [
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(BG)),
                (Kind::Mask, [42.0, 18.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [40.0, 34.0, 20.0, 2.0], rgba(FG)),
                (Kind::Solid, [60.0, 0.0, 3.0, 40.0], rgba(FG)),
            ]
        );
    }

    #[test]
    fn a_scaled_preedit_wider_than_the_grid_ends_its_glyphs_underlines_and_cursor_inside_it() {
        // abcde and its end cursor at 2x take 120 pixels, more than the 80-pixel grid. s stops at
        // x0 − L = 40, so a starts at 0, a to d end inside the grid, and e and the cursor do not.
        let at = on_run(CursorShape::Block, true);
        let drawn = draw("abcde", 5, &at);
        let glyphs: Vec<_> = drawn
            .iter()
            .filter(|(kind, ..)| *kind == Kind::Mask)
            .map(|(_, rect, _)| rect[0])
            .collect();
        assert_eq!(glyphs, [2.0, 22.0, 42.0, 62.0]);
        assert!(
            drawn
                .iter()
                .all(|(_, rect, color)| *color != rgba(FG) || rect[0] + rect[2] <= 80.0),
            "no glyph, underline, or cursor in the preedit's foreground ends past the grid"
        );
        let busy = Anchor { busy: true, ..at };
        assert_eq!(draw("ab", 0, &busy).len(), 7, "no cursor while busy");
    }

    #[test]
    fn on_a_run_without_a_reserved_row_the_preedit_stays_at_its_own_size() {
        let at = on_run(CursorShape::Block, false);
        let mut own_size = draw("a", 1, &anchor((1, 4), CursorShape::Block));
        // First, the cursor's span in the run's own row hides the frame's cursor.
        own_size.insert(0, (Kind::Solid, [40.0, 20.0, 10.0, 20.0], rgba(BG)));
        assert_eq!(draw("a", 1, &at), own_size);
    }

    #[test]
    fn on_a_run_without_a_reserved_row_the_preedit_hides_the_frames_cursor_left_of_its_cell() {
        // A 1.5x run "AB" on row 0, which has no reserved row. B is in column 2, but its span is
        // 15 to 30 pixels, so the frame's bar is at 15 and the preedit starts at 20.
        let at = Anchor {
            run: Some(RunCursor {
                row: 0,
                col: 0,
                percent: 150,
                reserved: false,
                left: 15,
                right: 30,
            }),
            ..anchor((0, 2), CursorShape::Vertical(25))
        };
        let drawn = draw("a", 1, &at);
        let top_solid_at = |x: f32, y: f32| {
            drawn
                .iter()
                .rev()
                .find(|(kind, [left, top, width, height], _)| {
                    *kind == Kind::Solid
                        && (*left..left + width).contains(&x)
                        && (*top..top + height).contains(&y)
                })
                .map(|(.., color)| *color)
        };
        assert_eq!(top_solid_at(15.5, 10.0), Some(rgba(BG)), "the frame's bar");
        assert_eq!(
            top_solid_at(30.5, 10.0),
            Some(rgba(FG)),
            "the preedit's bar"
        );
    }

    #[test]
    fn the_rect_for_the_input_method_takes_the_runs_scale_and_two_rows() {
        let rect = |text: Option<&str>, anchor: &Anchor| {
            let preedit = text.map(|text| Preedit {
                text: text.to_owned(),
                cursor_utf16: 0,
            });
            super::rect(preedit.as_ref(), anchor, &METRICS)
        };
        let reserved = on_run(CursorShape::Block, true);
        // Without a preedit, the cursor's span over the run's two rows.
        assert_eq!(rect(None, &reserved), [40.0, 0.0, 10.0, 40.0]);
        // With one, the span of its first character, moved left with it.
        assert_eq!(rect(Some("かa"), &reserved), [0.0, 0.0, 40.0, 40.0]);
        // A run without a reserved row draws the preedit at 1x, so the rect is its first cell.
        let unreserved = on_run(CursorShape::Block, false);
        assert_eq!(rect(None, &unreserved), [40.0, 0.0, 10.0, 40.0]);
        assert_eq!(rect(Some("a"), &unreserved), [40.0, 20.0, 10.0, 20.0]);
        // Away from a run, the rect is one cell.
        assert_eq!(
            rect(None, &anchor((1, 3), CursorShape::Block)),
            [30.0, 20.0, 10.0, 20.0]
        );
    }
}
