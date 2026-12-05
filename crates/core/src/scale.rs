//! The runs of enlarged characters that a plugin marked and nvim laid out in the grid (spec.md
//! 「拡大の並び」). Only the grid decides them, so the golden tests check them without AppKit.

use crate::ui::{Scale, Ui};

/// The runs of one grid, and where the cursor draws when it is on one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// Row by row, and left to right in a row.
    pub runs: Vec<Run>,
    pub cursor: Option<CursorSpan>,
    /// Each cell's role row by row, or empty when there is no run.
    roles: Vec<Role>,
    cols: u16,
}

/// Characters at one scale that draw over two rows: the reserved row above and their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The row of the characters.
    pub row: u16,
    pub col: u16,
    /// The column after the run's last cell.
    pub end: u16,
    /// The scale times 100, 101 to 200.
    pub percent: u16,
    /// Whether the row above is the run's reserved row. Without one, the run draws only inside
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
    let unmarked = |row, col| matches!(ui.hl(row, col).scale, Scale::None | Scale::Shrink(_));
    let pad = |row, col| ui.hl(row, col).scale == Scale::Pad && ui.cell(row, col) == " ";
    // nvim draws showbreak and breakindent on a reserved row and on the row below it alike.
    let repeats_below = |row: u16, col| {
        row + 1 < rows
            && ui.cell(row + 1, col) == ui.cell(row, col)
            && ui.hl_id(row + 1, col) == ui.hl_id(row, col)
    };
    // The scale of an enlarged character, or None for any other cell.
    let enlarged = |row: u16, col| {
        let Scale::Enlarge(percent) = ui.hl(row, col).scale else {
            return None;
        };
        let text = ui.cell(row, col);
        let clear_above = row == 0 || pad(row - 1, col) || unmarked(row - 1, col);
        let own = text == " " || !repeats_below(row, col);
        (!text.is_empty() && clear_above && own).then_some(percent)
    };

    let mut roles = vec![Role::Plain; usize::from(cols) * usize::from(rows)];
    let mut runs = Vec::new();
    for row in 0..rows {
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
            // A run of spaces only is breakindent, which draws as it always has.
            if chars.iter().all(|c| ui.cell(row, c.col) == " ") {
                continue;
            }
            let span = start..col;
            // The row above holds no other run yet but those of its own row, so a cell there with
            // a role belongs to another run.
            let reserved = row > 0
                && span.clone().all(|c| {
                    roles[index(row - 1, c)] == Role::Plain
                        && (pad(row - 1, c) || unmarked(row - 1, c))
                })
                && (0..cols).any(|c| pad(row - 1, c));
            for c in span {
                roles[index(row, c)] = Role::Run;
                if reserved {
                    roles[index(row - 1, c)] = if pad(row - 1, c) {
                        Role::Run
                    } else {
                        Role::Over
                    };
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
    // A float over a run's last pads cuts the run short, but its last char's span still reaches
    // the columns the plugin padded. Cells there draw over the run.
    for run in &runs {
        let missing = run.end..padded_end(run).min(u32::from(cols)) as u16;
        let reserved = run.reserved.then(|| run.row - 1);
        for row in std::iter::once(run.row).chain(reserved) {
            for c in missing.clone() {
                if roles[index(row, c)] == Role::Plain && !pad(row, c) {
                    roles[index(row, c)] = Role::Over;
                }
            }
        }
    }
    let cursor = cursor(ui, &runs, cell_width);
    if runs.is_empty() {
        roles.clear();
    }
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
    let on_char = runs.iter().enumerate().find_map(|(run, r)| {
        let k = r.chars.iter().position(|c| r.row == row && c.col == col)?;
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
        runs.iter().enumerate().find_map(|(run, r)| {
            let left = r.chars.last()?.right;
            let cut_short = u32::from(r.end) < padded_end(r);
            (r.row == row && r.end == col && !cut_short).then_some(CursorSpan {
                run,
                char: None,
                left,
                right: left + cell_width,
            })
        })
    })
}
