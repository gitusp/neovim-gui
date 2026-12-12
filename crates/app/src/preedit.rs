//! The IME preedit, drawn over the last frame (spec.md 「preedit」). nvim never sees the preedit, so
//! unicode-width decides how many cells each character takes, not the grid's wide cells.

use std::ops::Range;

use neovim_gui_core::scale;
use neovim_gui_core::ui::{CursorShape, Ui};
use unicode_width::UnicodeWidthChar;

use crate::frame::{Cell, Glyphs, Instance, Metrics, RunRows, Style, cursor_rect, glyph, text};

/// The marked text that the input method has not committed yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Preedit {
    pub text: String,
    pub selected_utf16: Range<usize>,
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
        RunRows::of(metrics, self.row, self.col, self.reserved).span(self.left, self.right)
    }
}

/// Where the preedit's cells lie, in pixels: from the left edge x0 of the cursor's cell at 1x, or
/// of the cursor's span at the scale g of a run with a reserved row, over the run's two rows
/// (spec.md 「preedit」, 「並びの上の preedit」).
struct Placed {
    /// The preedit's cells, counted from 0, and the cell of its cursor (`layout`).
    pieces: Vec<Piece>,
    cursor: Option<u16>,
    /// x0 − s, where s is how far the preedit moves left.
    start: f64,
    /// g × cell_width.
    step: f64,
    top: f32,
    height: f32,
    /// The grid's right edge.
    right: f32,
    percent: Option<u16>,
}

impl Placed {
    fn new(preedit: &Preedit, anchor: &Anchor, metrics: &Metrics) -> Option<Placed> {
        let (row, col) = anchor.cursor;
        let (cols, rows) = anchor.size;
        if row >= rows || col >= cols {
            return None;
        }
        let run = anchor.run.filter(|run| run.reserved);
        let cell = Cell::at(metrics, row, col).rect(false);
        let [x0, top, _, height] = run.map_or(cell, |run| run.span(metrics));
        let percent = run.map(|run| run.percent);
        let (pieces, cursor) = layout(&preedit.text, preedit.selected_utf16.clone());
        let n = pieces
            .last()
            .map_or(0, |piece| u32::from(piece.col) + u32::from(piece.width));
        let x0 = f64::from(x0);
        let left = Cell::at(metrics, 0, 0).rect(false)[0];
        let right = Cell::at(metrics, 0, cols).rect(false)[0];
        let step = f64::from(percent.unwrap_or(100)) * f64::from(metrics.cell.0) / 100.0;
        let over = x0 + step * (f64::from(n) + 1.0) - f64::from(right);
        let shift = over.max(0.0).min(x0 - f64::from(left));
        Some(Placed {
            pieces,
            cursor,
            start: x0 - shift,
            step,
            top,
            height,
            right,
            percent,
        })
    }

    /// `at(c)`: the left edge of the preedit's cell c, rounded to a pixel.
    fn at(&self, c: u32) -> f32 {
        (self.start + self.step * f64::from(c)).round() as f32
    }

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
struct Piece {
    col: u16,
    /// 1 or 2 cells.
    width: u16,
    text: String,
    selected: bool,
}

impl Piece {
    fn colors(&self, (fg, bg): (u32, u32)) -> (u32, u32) {
        if self.selected { (bg, fg) } else { (fg, bg) }
    }
}

/// The preedit's cells and, unless one of them is selected, the cell of its cursor.
fn layout(text: &str, selected_utf16: Range<usize>) -> (Vec<Piece>, Option<u16>) {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut col = 0u16;
    let mut end = None;
    let mut utf16 = 0;
    for c in text.chars() {
        let width = c.width().unwrap_or(0) as u16;
        match pieces.last_mut() {
            Some(last) if width == 0 => last.text.push(c),
            _ => {
                if end.is_none() && utf16 >= selected_utf16.end {
                    end = Some(col);
                }
                let width = width.max(1);
                pieces.push(Piece {
                    col,
                    width,
                    text: c.to_string(),
                    selected: selected_utf16.contains(&utf16),
                });
                col = col.saturating_add(width);
            }
        }
        utf16 += c.len_utf16();
    }
    let selected = pieces.iter().any(|piece| piece.selected);
    (pieces, (!selected).then_some(end.unwrap_or(col)))
}

/// The rect, in pixels, that firstRectForCharacterRange reports over the frame that `anchor` came
/// from: the preedit's first character, or the cursor without a preedit. On a run, the rect takes
/// the run's scale and two rows (spec.md 「NSTextInputClient」, 「並びの上の preedit」).
pub fn rect(preedit: Option<&Preedit>, anchor: &Anchor, metrics: &Metrics) -> [f32; 4] {
    let Some(placed) = preedit.and_then(|preedit| Placed::new(preedit, anchor, metrics)) else {
        let (row, col) = anchor.cursor;
        let cell = Cell::at(metrics, row, col).rect(false);
        return anchor.run.map_or(cell, |run| run.span(metrics));
    };
    placed.span(0, placed.percent.map_or(1, |_| placed.pieces[0].width))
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
    let Some(placed) = Placed::new(preedit, anchor, metrics) else {
        return Vec::new();
    };
    let (fg, bg) = anchor.colors;
    let at = match placed.percent {
        Some(percent) => metrics.run_lines(percent),
        None => metrics.lines(),
    };
    let style = Style {
        bold: false,
        italic: false,
        percent: placed.percent.unwrap_or(100),
        baseline: at.baseline,
    };
    let mut draw = |piece: &Piece, span, color, out: &mut Vec<Instance>| match placed.percent {
        Some(_) => out.extend(glyph(glyphs, &piece.text, style, span, color)),
        None => text(metrics, glyphs, &piece.text, style, span, color, out),
    };
    let mut instances = Vec::new();
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for piece in &placed.pieces {
        let span = placed.span(piece.col, piece.width);
        if !placed.fits(span) {
            continue;
        }
        let [x, y, width, _] = span;
        let (ink, paper) = piece.colors(anchor.colors);
        instances.push(Instance::solid(span, paper));
        draw(piece, span, ink, &mut texts);
        let underline = [x, y + at.underline as f32, width, at.thickness as f32];
        lines.push(Instance::solid(underline, ink));
    }
    instances.extend(texts);
    instances.extend(lines);
    let Some(col) = placed.cursor.filter(|_| !anchor.busy) else {
        return instances;
    };
    let piece = placed.pieces.iter().find(|piece| piece.col == col);
    let span = placed.span(col, piece.map_or(1, |piece| piece.width));
    if !placed.fits(span) {
        return instances;
    }
    // The cursor swaps the preedit's colors.
    let cursor = cursor_rect(anchor.shape, span, metrics);
    instances.push(Instance::solid(cursor, fg));
    if anchor.shape == CursorShape::Block
        && let Some(piece) = piece
    {
        draw(piece, span, bg, &mut instances);
    }
    instances
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Drawn, Glyph, Kind, rgba};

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

    fn draw(
        text: &str,
        selected_utf16: Range<usize>,
        anchor: &Anchor,
    ) -> Vec<(Kind, [f32; 4], [f32; 4])> {
        let preedit = Preedit {
            text: text.to_owned(),
            selected_utf16,
        };
        overlay(&preedit, anchor, &METRICS, &mut FakeGlyphs)
            .iter()
            .map(|i| (i.kind, i.rect, i.color))
            .collect()
    }

    #[test]
    fn zero_width_characters_join_the_cell_before_them() {
        struct Asked(Vec<String>);

        impl Glyphs for Asked {
            fn glyph(&mut self, text: &str, _: bool, _: bool, _: u16) -> Option<Glyph> {
                self.0.push(text.to_owned());
                None
            }

            fn drawn(&mut self, _shape: Drawn) -> Option<Glyph> {
                None
            }
        }

        let cells = |text: &str| {
            let preedit = Preedit {
                text: text.to_owned(),
                selected_utf16: 0..0,
            };
            let mut asked = Asked(Vec::new());
            let at = anchor((0, 0), CursorShape::Vertical(25));
            let widths: Vec<f32> = overlay(&preedit, &at, &METRICS, &mut asked)
                .iter()
                .filter(|i| i.color == rgba(BG))
                .map(|i| i.rect[2])
                .collect();
            (asked.0, widths)
        };
        // か + combining dakuten, then a variation selector after a.
        assert_eq!(
            cells("か\u{3099}a\u{fe0f}"),
            (
                vec!["か\u{3099}".to_owned(), "a\u{fe0f}".to_owned()],
                vec![20.0, 10.0]
            )
        );
        // With nothing before it, a zero-width character takes one cell.
        assert_eq!(
            cells("\u{3099}か"),
            (
                vec!["\u{3099}".to_owned(), "か".to_owned()],
                vec![10.0, 20.0]
            )
        );
    }

    #[test]
    fn an_empty_range_puts_the_cursor_on_the_cell_that_starts_at_it() {
        let cursor = |text, at| {
            let drawn = draw(text, at..at, &anchor((0, 0), CursorShape::Vertical(25)));
            drawn.last().unwrap().1[0]
        };
        assert_eq!(cursor("▽かな", 0), 0.0);
        assert_eq!(cursor("▽かな", 1), 10.0);
        assert_eq!(cursor("▽かな", 2), 30.0);
        // At the end, the cursor goes right of the preedit.
        assert_eq!(cursor("▽かな", 3), 50.0);
        // Inside a surrogate pair or before a zero-width character, it moves to the next cell.
        assert_eq!(cursor("😀a", 1), 20.0);
        assert_eq!(cursor("か\u{3099}a", 1), 20.0);
    }

    #[test]
    fn a_preedit_that_passes_the_right_edge_moves_left_until_its_end_cursor_is_in_the_last_column()
    {
        let from = |col| {
            let drawn = draw("かな", 2..2, &anchor((0, col), CursorShape::Block));
            [drawn[0].1, drawn[1].1, drawn.last().unwrap().1]
        };
        let moved = [
            [30.0, 0.0, 20.0, 20.0],
            [50.0, 0.0, 20.0, 20.0],
            [70.0, 0.0, 10.0, 20.0],
        ];
        // From the last column of the 8-column grid, as in issue #65.
        assert_eq!(from(7), moved);
        // The preedit fits, and only its end cursor would pass the edge.
        assert_eq!(from(4), moved);
        // With room for the end cursor, the preedit stays at the cursor's cell.
        assert_eq!(from(3), moved);
        assert_eq!(from(2)[0], [20.0, 0.0, 20.0, 20.0]);
    }

    #[test]
    fn a_preedit_wider_than_the_grid_starts_at_column_0_and_drops_what_passes_the_right_edge() {
        let at = anchor((0, 5), CursorShape::Block);
        let wide = draw("abcdefgかd", 9..9, &at);
        assert_eq!(wide.len(), 21);
        let cells: Vec<f32> = wide[..7].iter().map(|(_, rect, _)| rect[0]).collect();
        assert_eq!(cells, [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0]);
        assert_eq!(
            draw("abcdefgかd", 1..1, &at)[21..],
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(FG)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        assert_eq!(draw("abcdefgかd", 7..7, &at), wide);
        // One cell narrower than the grid, the preedit leaves the last column to its end cursor.
        let narrower = draw("abcdefg", 7..7, &at);
        assert_eq!(narrower[..21], wide);
        assert_eq!(
            narrower[21..],
            [(Kind::Solid, [70.0, 0.0, 10.0, 20.0], rgba(FG))]
        );
    }

    #[test]
    fn the_preedit_is_underlined_in_the_default_colors_with_the_cursor_inside() {
        let at = anchor((1, 2), CursorShape::Vertical(25));
        assert_eq!(
            draw("▽か", 1..1, &at),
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
        let cursor = &draw("▽か", 1..1, &at)[6..];
        assert_eq!(
            cursor,
            [
                (Kind::Solid, [10.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        // Right of the preedit, the block covers one grid cell and draws no glyph.
        let cursor = &draw("▽か", 2..2, &at)[6..];
        assert_eq!(cursor, [(Kind::Solid, [30.0, 0.0, 10.0, 20.0], rgba(FG))]);
    }

    #[test]
    fn a_preedit_moved_left_draws_in_the_columns_it_moved_to() {
        // From the last column of an 8-column grid, かな moves to columns 3 to 6, and the block on
        // か covers columns 3 and 4.
        let at = anchor((0, 7), CursorShape::Block);
        assert_eq!(
            draw("かな", 0..0, &at),
            [
                (Kind::Solid, [30.0, 0.0, 20.0, 20.0], rgba(BG)),
                (Kind::Solid, [50.0, 0.0, 20.0, 20.0], rgba(BG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Mask, [52.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [30.0, 17.0, 20.0, 1.0], rgba(FG)),
                (Kind::Solid, [50.0, 17.0, 20.0, 1.0], rgba(FG)),
                (Kind::Solid, [30.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
    }

    #[test]
    fn a_selected_range_swaps_the_preedit_colors_and_draws_no_cursor() {
        let block = draw("▼ワa", 1..2, &anchor((0, 0), CursorShape::Block));
        assert_eq!(
            block,
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Solid, [10.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Solid, [30.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(BG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], rgba(FG)),
                (Kind::Solid, [10.0, 17.0, 20.0, 1.0], rgba(BG)),
                (Kind::Solid, [30.0, 17.0, 10.0, 1.0], rgba(FG)),
            ]
        );
        let bar = draw("▼ワa", 1..2, &anchor((0, 0), CursorShape::Vertical(25)));
        assert_eq!(bar, block);
    }

    #[test]
    fn a_selected_range_moves_the_preedit_left_as_far_as_the_end_cursor_would() {
        let at = anchor((0, 7), CursorShape::Block);
        assert_eq!(
            draw("かな", 0..2, &at),
            [
                (Kind::Solid, [30.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Solid, [50.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Mask, [32.0, 3.0, 6.0, 14.0], rgba(BG)),
                (Kind::Mask, [52.0, 3.0, 6.0, 14.0], rgba(BG)),
                (Kind::Solid, [30.0, 17.0, 20.0, 1.0], rgba(BG)),
                (Kind::Solid, [50.0, 17.0, 20.0, 1.0], rgba(BG)),
            ]
        );
    }

    #[test]
    fn a_range_edge_inside_a_character_points_to_the_next_cell() {
        let at = anchor((0, 0), CursorShape::Block);
        assert_eq!(
            draw("😀a", 0..1, &at),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 20.0], rgba(FG)),
                (Kind::Solid, [20.0, 0.0, 10.0, 20.0], rgba(BG)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(BG)),
                (Kind::Mask, [22.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [0.0, 17.0, 20.0, 1.0], rgba(BG)),
                (Kind::Solid, [20.0, 17.0, 10.0, 1.0], rgba(FG)),
            ]
        );
        assert_eq!(
            draw("😀a", 1..3, &at),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 20.0], rgba(BG)),
                (Kind::Solid, [20.0, 0.0, 10.0, 20.0], rgba(FG)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(FG)),
                (Kind::Mask, [22.0, 3.0, 6.0, 14.0], rgba(BG)),
                (Kind::Solid, [0.0, 17.0, 20.0, 1.0], rgba(FG)),
                (Kind::Solid, [20.0, 17.0, 10.0, 1.0], rgba(BG)),
            ]
        );
        let none = draw("😀a", 1..2, &at);
        assert_eq!(
            none[6..],
            [
                (Kind::Solid, [20.0, 0.0, 10.0, 20.0], rgba(FG)),
                (Kind::Mask, [22.0, 3.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        assert_eq!(none, draw("😀a", 2..2, &at));
    }

    #[test]
    fn busy_or_an_outside_cursor_hides_what_it_should() {
        let busy = Anchor {
            busy: true,
            ..anchor((0, 0), CursorShape::Block)
        };
        assert_eq!(draw("a", 0..0, &busy).len(), 3, "no cursor while busy");
        assert!(draw("a", 0..0, &anchor((2, 0), CursorShape::Block)).is_empty());
        assert!(draw("a", 0..0, &anchor((0, 8), CursorShape::Block)).is_empty());
    }

    #[test]
    fn a_block_element_draws_as_rects_under_the_block_cursor_too() {
        let at = anchor((0, 0), CursorShape::Block);
        assert_eq!(
            draw("▐", 0..0, &at),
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
            draw("╶", 0..0, &at),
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
            draw("かa", 2..2, &at),
            [
                (Kind::Solid, [0.0, 0.0, 40.0, 40.0], rgba(BG)),
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(BG)),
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
            draw("かa", 1..1, &at)[6..],
            [
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(FG)),
                (Kind::Mask, [42.0, 18.0, 6.0, 14.0], rgba(BG)),
            ]
        );
        let preedit = Preedit {
            text: "かa".to_owned(),
            selected_utf16: 2..2,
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
            draw("a", 1..1, &at),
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
        let drawn = draw("abcde", 5..5, &at);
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
        assert_eq!(draw("ab", 0..0, &busy).len(), 6, "no cursor while busy");
    }

    #[test]
    fn on_a_run_a_selected_range_swaps_the_colors_at_the_runs_scale_and_draws_no_cursor() {
        let block = draw("かa", 0..1, &on_run(CursorShape::Block, true));
        assert_eq!(
            block,
            [
                (Kind::Solid, [0.0, 0.0, 40.0, 40.0], rgba(FG)),
                (Kind::Solid, [40.0, 0.0, 20.0, 40.0], rgba(BG)),
                (Kind::Mask, [2.0, 18.0, 6.0, 14.0], rgba(BG)),
                (Kind::Mask, [42.0, 18.0, 6.0, 14.0], rgba(FG)),
                (Kind::Solid, [0.0, 34.0, 40.0, 2.0], rgba(BG)),
                (Kind::Solid, [40.0, 34.0, 20.0, 2.0], rgba(FG)),
            ]
        );
        let bar = draw("かa", 0..1, &on_run(CursorShape::Vertical(25), true));
        assert_eq!(bar, block);
    }

    #[test]
    fn on_a_run_without_a_reserved_row_the_preedit_stays_at_its_own_size() {
        let at = on_run(CursorShape::Block, false);
        let own_size = draw("a", 1..1, &anchor((1, 4), CursorShape::Block));
        assert_eq!(draw("a", 1..1, &at), own_size);
    }

    #[test]
    fn the_rect_for_the_input_method_takes_the_runs_scale_and_two_rows() {
        let rect = |text: Option<&str>, anchor: &Anchor| {
            let preedit = text.map(|text| Preedit {
                text: text.to_owned(),
                selected_utf16: 0..0,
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
