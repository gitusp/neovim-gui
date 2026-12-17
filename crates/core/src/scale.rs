//! The runs of enlarged characters that a plugin marked and nvim laid out in the grid (spec.md
//! 「拡大の並び」). Only the grid decides them, so the golden tests check them without AppKit.

use crate::ui::{Scale, Ui};

/// The runs of one grid, and where the cursor draws when it is on one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// Row by row, and left to right in a row.
    pub runs: Vec<Run>,
    pub cursor: Option<CursorSpan>,
    /// Each cell's role row by row, or empty when no cell enlarges.
    roles: Vec<Role>,
    cols: u16,
}

/// Characters at one scale that draw over two rows: their own and the reserved row below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The row of the characters.
    pub row: u16,
    pub col: u16,
    /// The column after the run's last cell.
    pub end: u16,
    /// The scale times 100, 101 to 200.
    pub percent: u16,
    /// Whether the row below is the run's reserved row. Without one, the run draws only inside
    /// its own row.
    pub reserved: bool,
    pub chars: Vec<RunChar>,
}

/// One enlarged character of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunChar {
    pub col: u16,
    /// The display width, 1 or 2.
    pub width: u16,
    /// The character's span, in pixels from the run's left edge.
    pub left: u32,
    pub right: u32,
}

/// The cursor's span on a run, in pixels from the run's left edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSpan {
    /// The index into `Layout::runs`.
    pub run: usize,
    /// The index into `Run::chars`, or None on the space right after the run's last cell.
    pub char: Option<usize>,
    pub left: u32,
    pub right: u32,
}

/// How a cell draws: by the normal rules, as part of a run, or over a run's glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Plain,
    Run,
    Over,
}

impl Layout {
    pub fn role(&self, row: u16, col: u16) -> Role {
        if col >= self.cols {
            return Role::Plain;
        }
        let index = usize::from(row) * usize::from(self.cols) + usize::from(col);
        self.roles.get(index).copied().unwrap_or(Role::Plain)
    }
}

/// The runs of the whole grid of `ui` (spec.md 「拡大の並び」). `cell_width` is the cell's width in
/// pixels. A shrink marker counts as no marker.
pub fn layout(ui: &Ui, cell_width: u32) -> Layout {
    if !ui.enlarges() {
        return Layout::default();
    }
    let (cols, rows) = ui.size();
    let index = |row: u16, col: u16| usize::from(row) * usize::from(cols) + usize::from(col);
    let pad = |row, col| ui.hl(row, col).scale == Scale::Pad && ui.cell(row, col) == " ";
    // A pad, or a cell with no marker.
    let clear =
        |row, col| pad(row, col) || matches!(ui.hl(row, col).scale, Scale::None | Scale::Shrink(_));
    // The scale of an enlarged character, or None for any other cell.
    let enlarged = |row: u16, col| {
        let Scale::Enlarge(percent) = ui.hl(row, col).scale else {
            return None;
        };
        let clear_below = row + 1 == rows || clear(row + 1, col);
        (!ui.cell(row, col).is_empty() && clear_below).then_some(percent)
    };

    let mut roles = vec![Role::Plain; usize::from(cols) * usize::from(rows)];
    let mut runs = Vec::new();
    // From the bottom up, so that the row below is laid out before a run checks it.
    for row in (0..rows).rev() {
        let mut col = 0;
        while col < cols {
            let Some(percent) = enlarged(row, col) else {
                col += 1;
                continue;
            };
            let start = col;
            let mut chars = Vec::new();
            let mut before = 0;
            while col < cols {
                if enlarged(row, col) == Some(percent) {
                    let width = if col + 1 < cols && ui.cell(row, col + 1).is_empty() {
                        2
                    } else {
                        1
                    };
                    let left = offset(percent, before, cell_width);
                    before += u32::from(width);
                    let right = offset(percent, before, cell_width);
                    chars.push(RunChar {
                        col,
                        width,
                        left,
                        right,
                    });
                    col += width;
                } else if pad(row, col) {
                    col += 1;
                } else {
                    break;
                }
            }
            let span = start..col;
            // The row below holds no other run yet but those of its own row, so a cell there with
            // a role belongs to another run.
            let below = row + 1;
            let reserved = below < rows
                && span
                    .clone()
                    .all(|c| roles[index(below, c)] == Role::Plain && clear(below, c))
                && (0..cols).any(|c| pad(below, c));
            for c in span {
                roles[index(row, c)] = Role::Run;
                if reserved {
                    roles[index(below, c)] = if pad(below, c) { Role::Run } else { Role::Over };
                }
            }
            runs.push(Run {
                row,
                col: start,
                end: col,
                percent,
                reserved,
                chars,
            });
        }
    }
    runs.sort_by_key(|run| run.row);
    // A float over a run's last pads cuts the run short, but its last char's span still reaches
    // the columns the plugin padded. Cells there draw over the run.
    for run in &runs {
        let missing = run.end..padded_end(run).min(u32::from(cols)) as u16;
        let reserved = run.reserved.then_some(run.row + 1);
        for row in std::iter::once(run.row).chain(reserved) {
            for c in missing.clone() {
                if roles[index(row, c)] == Role::Plain && !pad(row, c) {
                    roles[index(row, c)] = Role::Over;
                }
            }
        }
    }
    let cursor = cursor(ui, &runs, cell_width);
    Layout {
        runs,
        cursor,
        roles,
        cols,
    }
}

/// `off(W)`: g × W × cell_width rounded half up, in whole pixels (spec.md 「拡大の並び」).
fn offset(percent: u16, width: u32, cell_width: u32) -> u32 {
    let pixels = u64::from(percent) * u64::from(width) * u64::from(cell_width);
    ((pixels + 50) / 100) as u32
}

/// The column after the columns that the plugin padded for `run`, c + n (spec.md 「拡大の並び」).
/// A run that ends before this column is cut short.
fn padded_end(run: &Run) -> u32 {
    let width = run.chars.iter().map(|c| u32::from(c.width)).sum();
    u32::from(run.col) + offset(run.percent, width, 1)
}

/// The cursor's span when it is on a run's character, or else on a space right after a run's
/// last cell (spec.md 「並びの上のカーソル」).
fn cursor(ui: &Ui, runs: &[Run], cell_width: u32) -> Option<CursorSpan> {
    let (row, col) = ui.cursor();
    let mut on_row = runs.iter().enumerate().filter(|(_, r)| r.row == row);
    let on_char = on_row.clone().find_map(|(run, r)| {
        let k = r.chars.iter().position(|c| c.col == col)?;
        let RunChar { left, right, .. } = r.chars[k];
        Some(CursorSpan {
            run,
            char: Some(k),
            left,
            right,
        })
    });
    on_char.or_else(|| {
        // Insert mode types at a heading's end into a space. Any other char there draws at 1x.
        // So does a space right after a run cut short. That cell is Over and would hide the span.
        let (cols, rows) = ui.size();
        if row >= rows || col >= cols || ui.cell(row, col) != " " {
            return None;
        }
        on_row.find_map(|(run, r)| {
            let left = r.chars.last()?.right;
            let cut_short = u32::from(r.end) < padded_end(r);
            (r.end == col && !cut_short).then_some(CursorSpan {
                run,
                char: None,
                left,
                right: left + cell_width,
            })
        })
    })
}
