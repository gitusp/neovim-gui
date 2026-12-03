//! The IME preedit, drawn over the last frame (spec.md 「preedit」). nvim never sees the preedit, so
//! unicode-width decides how many cells each character takes, not the grid's wide cells.

use neovim_gui_core::ui::{CursorShape, Ui};
use unicode_width::UnicodeWidthChar;

use crate::frame::{Cell, Glyphs, Instance, Metrics, Style, cursor_rect, text};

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
}

impl Anchor {
    pub fn of(ui: &Ui) -> Anchor {
        let (fg, bg, _) = ui.default_colors();
        Anchor {
            cursor: ui.cursor(),
            size: ui.size(),
            colors: (fg, bg),
            shape: ui.cursor_shape(),
            busy: ui.busy(),
        }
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

/// The cell of the preedit's first character over the frame that `anchor` came from, or the
/// frame's cursor's cell without a preedit (spec.md 「NSTextInputClient」).
pub fn start(preedit: Option<&Preedit>, anchor: &Anchor) -> (u16, u16) {
    let (row, col) = anchor.cursor;
    let first = preedit
        .and_then(|preedit| place(preedit, anchor))
        .and_then(|layout| layout.pieces.first().map(|piece| piece.col));
    (row, first.unwrap_or(col))
}

/// The preedit's instances over the frame that `anchor` came from, in the frame's order:
/// backgrounds, glyphs, underlines, then the cursor.
pub fn overlay(
    preedit: &Preedit,
    anchor: &Anchor,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
) -> Vec<Instance> {
    let Some(layout) = place(preedit, anchor) else {
        return Vec::new();
    };
    let row = anchor.cursor.0;
    let (fg, bg) = anchor.colors;
    let mut instances = Vec::new();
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
}
