//! Turns the grid into the instances of one frame (spec.md 「描画」). Nothing here touches Metal, so
//! the tests below check a frame without a GPU.

use neovim_gui_core::ui::{CursorShape, HlAttr, Ui};

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Solid = 0,
    /// An atlas image whose alpha is tinted with the instance color.
    Mask = 1,
    /// An atlas image drawn with its own colors, such as an emoji.
    Color = 2,
}

/// One quad. The layout matches `Instance` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    /// x, y, width, and height in pixels, from the top left of the drawable.
    pub rect: [f32; 4],
    /// x, y, width, and height in atlas pixels. Solid ignores it.
    pub atlas: [f32; 4],
    /// RGBA in 0..=1, with RGB premultiplied by alpha. Alpha is 1 except for the shades ░, ▒, and
    /// ▓ (spec.md 「ブロック要素」).
    pub color: [f32; 4],
    pub kind: Kind,
    _pad: [u32; 3],
}

/// Where the atlas keeps one image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// x, y, width, and height in atlas pixels.
    pub atlas: [f32; 4],
    /// From the pen on the baseline to the image's top left, in pixels.
    pub offset: (i32, i32),
    /// The advance in pixels.
    pub advance: f64,
    pub color: bool,
}

pub trait Glyphs {
    /// The font's image of one cell's text, or None when it draws nothing, such as a space.
    fn glyph(&mut self, text: &str, bold: bool, italic: bool) -> Option<Glyph>;
    fn drawn(&mut self, shape: Drawn) -> Option<Glyph>;
    /// One cell of the undercurl wave, or None when it cannot be drawn.
    fn undercurl(&mut self) -> Option<Glyph>;
}

/// The font measured in pixels at one backing scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Cell width and height, at least 1 (spec.md 「セルの位置」).
    pub cell: (u32, u32),
    /// The margin left of and above the grid, in whole pixels.
    pub padding: f64,
    /// From the cell's top edge.
    pub baseline: i32,
    /// The underline's top edge, from the cell's top edge.
    pub underline: i32,
    /// The strikethrough's top edge, from the cell's top edge.
    pub strikethrough: i32,
    /// The thickness of the underline, strikethrough, and overline, at least 1.
    pub thickness: i32,
    /// The thin box drawing line's thickness, at least 1 (spec.md 「罫線」).
    pub box_line: i32,
}

impl Metrics {
    /// The side of the square that holds an arc's curve: half the smaller of the cell's width and
    /// height, rounded down (spec.md 「罫線」).
    pub fn arc_size(&self) -> usize {
        (self.cell.0.min(self.cell.1) / 2) as usize
    }
}

/// Builds the frame in drawing order: backgrounds, glyphs, lines, then the cursor.
pub fn build(ui: &Ui, metrics: &Metrics, glyphs: &mut impl Glyphs) -> Vec<Instance> {
    let (cols, rows) = ui.size();
    let (fg, bg, _) = ui.default_colors();
    let mut backgrounds = Vec::new();
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            let cell = Cell::at(metrics, row, col);
            let hl = ui.hl(row, col);
            let colors = Colors::of(hl, (fg, bg));
            if colors.bg != bg {
                backgrounds.push(Instance::solid(cell.rect(false), colors.bg));
            }
            if !hl.conceal {
                text(
                    metrics,
                    glyphs,
                    ui.cell(row, col),
                    (hl.bold, hl.italic),
                    cell.rect(wide(ui, (row, col))),
                    colors.fg,
                    &mut texts,
                );
            }
            let line = |top: i32| {
                let y = cell.y + top as f32;
                [cell.x, y, cell.width, metrics.thickness as f32]
            };
            if hl.underline {
                lines.push(Instance::solid(line(metrics.underline), colors.special));
            }
            if hl.undercurl
                && let Some(wave) = glyphs.undercurl()
            {
                lines.push(place(&wave, metrics, cell.rect(false), colors.special));
            }
            if hl.strikethrough {
                lines.push(Instance::solid(line(metrics.strikethrough), colors.fg));
            }
            if hl.overline {
                lines.push(Instance::solid(line(0), colors.fg));
            }
        }
    }
    backgrounds.extend(texts);
    backgrounds.extend(lines);
    backgrounds.extend(cursor(ui, metrics, glyphs));
    backgrounds
}

/// The cursor's rect, and for Block the glyph under it in the cursor's foreground (spec.md
/// 「カーソル」).
fn cursor(ui: &Ui, metrics: &Metrics, glyphs: &mut impl Glyphs) -> Vec<Instance> {
    let (row, col) = ui.cursor();
    let (cols, rows) = ui.size();
    let hidden = ui.cursor_hl().is_some_and(|hl| hl.blend == 100);
    if ui.busy() || hidden || row >= rows || col >= cols {
        return Vec::new();
    }
    let (fg, bg, _) = ui.default_colors();
    let hl = ui.hl(row, col);
    let under = Colors::of(hl, (fg, bg));
    let (cursor_fg, cursor_bg) = match ui.cursor_hl() {
        None => (under.bg, under.fg),
        Some(hl) => {
            let colors = Colors::of(hl, (fg, bg));
            (colors.fg, colors.bg)
        }
    };
    let cell = Cell::at(metrics, row, col);
    let shape = ui.cursor_shape();
    let wide = wide(ui, (row, col));
    let mut instances = vec![Instance::solid(cursor_rect(shape, &cell, wide), cursor_bg)];
    if shape == CursorShape::Block && !hl.conceal {
        text(
            metrics,
            glyphs,
            ui.cell(row, col),
            (hl.bold, hl.italic),
            cell.rect(wide),
            cursor_fg,
            &mut instances,
        );
    }
    instances
}

/// The part of the cell that a cursor of `shape` covers. Vertical stays a share of one cell.
pub fn cursor_rect(shape: CursorShape, cell: &Cell, wide: bool) -> [f32; 4] {
    let [x, y, width, height] = cell.rect(wide);
    let percent = |length: f32, n: u8| (length * f32::from(n) / 100.0).round().max(1.0);
    match shape {
        CursorShape::Block => [x, y, width, height],
        CursorShape::Horizontal(n) => {
            let h = percent(height, n);
            [x, y + height - h, width, h]
        }
        CursorShape::Vertical(n) => [x, y, percent(cell.width, n), height],
    }
}

impl Instance {
    pub fn solid(rect: [f32; 4], color: u32) -> Instance {
        Instance {
            rect,
            atlas: [0.0; 4],
            color: rgba(color),
            kind: Kind::Solid,
            _pad: [0; 3],
        }
    }

    fn image(rect: [f32; 4], glyph: &Glyph, color: u32) -> Instance {
        Instance {
            rect,
            atlas: glyph.atlas,
            color: rgba(color),
            kind: if glyph.color { Kind::Color } else { Kind::Mask },
            _pad: [0; 3],
        }
    }
}

/// A cell's top left corner and size in pixels (spec.md 「セルの位置」).
pub struct Cell {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Cell {
    pub fn at(metrics: &Metrics, row: u16, col: u16) -> Cell {
        let edge = |i: u16, size: u32| (metrics.padding + f64::from(i) * f64::from(size)) as f32;
        let (width, height) = metrics.cell;
        Cell {
            x: edge(col, width),
            y: edge(row, height),
            width: width as f32,
            height: height as f32,
        }
    }

    /// The cell's rect, or with `wide` the rect of this cell and the next.
    pub fn rect(&self, wide: bool) -> [f32; 4] {
        let cells = if wide { 2.0 } else { 1.0 };
        [self.x, self.y, cells * self.width, self.height]
    }
}

/// Whether the cell is the left half of a wide character (R4.2).
fn wide(ui: &Ui, (row, col): (u16, u16)) -> bool {
    col + 1 < ui.size().0 && ui.cell(row, col + 1).is_empty()
}

/// One cell's text in `color` over `span`, the rect of the one or two cells it takes. A space
/// draws nothing (spec.md 「描画」), a block element draws as rects that fill `span` (spec.md
/// 「ブロック要素」), and a box drawing character as lines over `span` (spec.md 「罫線」).
pub fn text(
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    text: &str,
    (bold, italic): (bool, bool),
    span: [f32; 4],
    color: u32,
    out: &mut Vec<Instance>,
) {
    if text.is_empty() || text == " " {
        return;
    }
    if let Some((rects, quarters)) = block_element(text) {
        let [x, y, width, height] = span;
        let edge = |start: f32, length: f32, n: u8| start + (length * f32::from(n) / 8.0).round();
        let opacity = f32::from(quarters) / 4.0;
        for &[left, top, right, bottom] in rects {
            let [x0, x1] = [left, right].map(|n| edge(x, width, n));
            let [y0, y1] = [top, bottom].map(|n| edge(y, height, n));
            let solid = Instance::solid([x0, y0, x1 - x0, y1 - y0], color);
            out.push(Instance {
                color: solid.color.map(|c| c * opacity),
                ..solid
            });
        }
    } else if let Some(shape) = box_drawing(text) {
        box_lines(shape, metrics, glyphs, span, color, out);
    } else if let Some(glyph) = glyphs.glyph(text, bold, italic) {
        out.push(place(&glyph, metrics, span, color));
    }
}

fn only_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The rects of a cell whose text is one block element, as `[left, top, right, bottom]` in
/// eighths of the cell, and their opacity in quarters (spec.md 「ブロック要素」).
fn block_element(text: &str) -> Option<(&'static [[u8; 4]], u8)> {
    let element: (&[[u8; 4]], u8) = match only_char(text)? {
        '▀' => (&[[0, 0, 8, 4]], 4),
        '▁' => (&[[0, 7, 8, 8]], 4),
        '▂' => (&[[0, 6, 8, 8]], 4),
        '▃' => (&[[0, 5, 8, 8]], 4),
        '▄' => (&[[0, 4, 8, 8]], 4),
        '▅' => (&[[0, 3, 8, 8]], 4),
        '▆' => (&[[0, 2, 8, 8]], 4),
        '▇' => (&[[0, 1, 8, 8]], 4),
        '█' => (&[[0, 0, 8, 8]], 4),
        '▉' => (&[[0, 0, 7, 8]], 4),
        '▊' => (&[[0, 0, 6, 8]], 4),
        '▋' => (&[[0, 0, 5, 8]], 4),
        '▌' => (&[[0, 0, 4, 8]], 4),
        '▍' => (&[[0, 0, 3, 8]], 4),
        '▎' => (&[[0, 0, 2, 8]], 4),
        '▏' => (&[[0, 0, 1, 8]], 4),
        '▐' => (&[[4, 0, 8, 8]], 4),
        '░' => (&[[0, 0, 8, 8]], 1),
        '▒' => (&[[0, 0, 8, 8]], 2),
        '▓' => (&[[0, 0, 8, 8]], 3),
        '▔' => (&[[0, 0, 8, 1]], 4),
        '▕' => (&[[7, 0, 8, 8]], 4),
        '▖' => (&[[0, 4, 4, 8]], 4),
        '▗' => (&[[4, 4, 8, 8]], 4),
        '▘' => (&[[0, 0, 4, 4]], 4),
        '▙' => (&[[0, 0, 4, 8], [4, 4, 8, 8]], 4),
        '▚' => (&[[0, 0, 4, 4], [4, 4, 8, 8]], 4),
        '▛' => (&[[0, 0, 8, 4], [0, 4, 4, 8]], 4),
        '▜' => (&[[0, 0, 8, 4], [4, 4, 8, 8]], 4),
        '▝' => (&[[4, 0, 8, 4]], 4),
        '▞' => (&[[4, 0, 8, 4], [0, 4, 4, 8]], 4),
        '▟' => (&[[4, 0, 8, 8], [0, 4, 4, 8]], 4),
        _ => return None,
    };
    Some(element)
}

/// What one box drawing character is made of (spec.md 「罫線」).
#[derive(Clone, Copy)]
enum BoxDrawing {
    /// The thickness of the up, right, down, and left arms, in thin lines.
    Arms([u8; 4]),
    /// A straight line, with arms as in `Arms`, cut into `n` short lines.
    Dashes(u8, [u8; 4]),
    /// Rects as `[left, top, right, bottom]` in the numbered positions of spec.md's double line
    /// table.
    Double(&'static [[usize; 4]]),
    /// A quarter circle that joins two thin arms.
    Arc(Corner),
    Diagonal(Diagonal),
}

/// Where an arc's two arms point: right or left, and down or up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Corner {
    pub right: bool,
    pub down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Diagonal {
    Rising,
    Falling,
    Cross,
}

/// The atlas key of an image that the GUI draws, which is its shape and not the cell text (spec.md
/// 「atlas」).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Drawn {
    Curve { corner: Corner, width: u32 },
    Diagonal { lines: Diagonal, width: u32 },
}

/// The shape of a cell whose text is one box drawing character (spec.md 「罫線」). The arms follow
/// the Unicode names.
fn box_drawing(text: &str) -> Option<BoxDrawing> {
    use BoxDrawing::{Arc, Arms, Dashes, Double};
    let shape = match only_char(text)? {
        '─' => Arms([0, 1, 0, 1]),
        '━' => Arms([0, 2, 0, 2]),
        '│' => Arms([1, 0, 1, 0]),
        '┃' => Arms([2, 0, 2, 0]),
        '┄' => Dashes(3, [0, 1, 0, 1]),
        '┅' => Dashes(3, [0, 2, 0, 2]),
        '┆' => Dashes(3, [1, 0, 1, 0]),
        '┇' => Dashes(3, [2, 0, 2, 0]),
        '┈' => Dashes(4, [0, 1, 0, 1]),
        '┉' => Dashes(4, [0, 2, 0, 2]),
        '┊' => Dashes(4, [1, 0, 1, 0]),
        '┋' => Dashes(4, [2, 0, 2, 0]),
        '┌' => Arms([0, 1, 1, 0]),
        '┍' => Arms([0, 2, 1, 0]),
        '┎' => Arms([0, 1, 2, 0]),
        '┏' => Arms([0, 2, 2, 0]),
        '┐' => Arms([0, 0, 1, 1]),
        '┑' => Arms([0, 0, 1, 2]),
        '┒' => Arms([0, 0, 2, 1]),
        '┓' => Arms([0, 0, 2, 2]),
        '└' => Arms([1, 1, 0, 0]),
        '┕' => Arms([1, 2, 0, 0]),
        '┖' => Arms([2, 1, 0, 0]),
        '┗' => Arms([2, 2, 0, 0]),
        '┘' => Arms([1, 0, 0, 1]),
        '┙' => Arms([1, 0, 0, 2]),
        '┚' => Arms([2, 0, 0, 1]),
        '┛' => Arms([2, 0, 0, 2]),
        '├' => Arms([1, 1, 1, 0]),
        '┝' => Arms([1, 2, 1, 0]),
        '┞' => Arms([2, 1, 1, 0]),
        '┟' => Arms([1, 1, 2, 0]),
        '┠' => Arms([2, 1, 2, 0]),
        '┡' => Arms([2, 2, 1, 0]),
        '┢' => Arms([1, 2, 2, 0]),
        '┣' => Arms([2, 2, 2, 0]),
        '┤' => Arms([1, 0, 1, 1]),
        '┥' => Arms([1, 0, 1, 2]),
        '┦' => Arms([2, 0, 1, 1]),
        '┧' => Arms([1, 0, 2, 1]),
        '┨' => Arms([2, 0, 2, 1]),
        '┩' => Arms([2, 0, 1, 2]),
        '┪' => Arms([1, 0, 2, 2]),
        '┫' => Arms([2, 0, 2, 2]),
        '┬' => Arms([0, 1, 1, 1]),
        '┭' => Arms([0, 1, 1, 2]),
        '┮' => Arms([0, 2, 1, 1]),
        '┯' => Arms([0, 2, 1, 2]),
        '┰' => Arms([0, 1, 2, 1]),
        '┱' => Arms([0, 1, 2, 2]),
        '┲' => Arms([0, 2, 2, 1]),
        '┳' => Arms([0, 2, 2, 2]),
        '┴' => Arms([1, 1, 0, 1]),
        '┵' => Arms([1, 1, 0, 2]),
        '┶' => Arms([1, 2, 0, 1]),
        '┷' => Arms([1, 2, 0, 2]),
        '┸' => Arms([2, 1, 0, 1]),
        '┹' => Arms([2, 1, 0, 2]),
        '┺' => Arms([2, 2, 0, 1]),
        '┻' => Arms([2, 2, 0, 2]),
        '┼' => Arms([1, 1, 1, 1]),
        '┽' => Arms([1, 1, 1, 2]),
        '┾' => Arms([1, 2, 1, 1]),
        '┿' => Arms([1, 2, 1, 2]),
        '╀' => Arms([2, 1, 1, 1]),
        '╁' => Arms([1, 1, 2, 1]),
        '╂' => Arms([2, 1, 2, 1]),
        '╃' => Arms([2, 1, 1, 2]),
        '╄' => Arms([2, 2, 1, 1]),
        '╅' => Arms([1, 1, 2, 2]),
        '╆' => Arms([1, 2, 2, 1]),
        '╇' => Arms([2, 2, 1, 2]),
        '╈' => Arms([1, 2, 2, 2]),
        '╉' => Arms([2, 1, 2, 2]),
        '╊' => Arms([2, 2, 2, 1]),
        '╋' => Arms([2, 2, 2, 2]),
        '╌' => Dashes(2, [0, 1, 0, 1]),
        '╍' => Dashes(2, [0, 2, 0, 2]),
        '╎' => Dashes(2, [1, 0, 1, 0]),
        '╏' => Dashes(2, [2, 0, 2, 0]),
        '═' => Double(&[[0, 1, 5, 2], [0, 3, 5, 4]]),
        '║' => Double(&[[1, 0, 2, 5], [3, 0, 4, 5]]),
        '╒' => Double(&[[2, 1, 3, 5], [2, 1, 5, 2], [3, 3, 5, 4]]),
        '╓' => Double(&[[1, 2, 5, 3], [1, 2, 2, 5], [3, 3, 4, 5]]),
        '╔' => Double(&[[1, 1, 5, 2], [1, 1, 2, 5], [3, 3, 5, 4], [3, 3, 4, 5]]),
        '╕' => Double(&[[2, 1, 3, 5], [0, 1, 3, 2], [0, 3, 2, 4]]),
        '╖' => Double(&[[0, 2, 4, 3], [3, 2, 4, 5], [1, 3, 2, 5]]),
        '╗' => Double(&[[0, 1, 4, 2], [3, 1, 4, 5], [0, 3, 2, 4], [1, 3, 2, 5]]),
        '╘' => Double(&[[2, 0, 3, 4], [2, 3, 5, 4], [3, 1, 5, 2]]),
        '╙' => Double(&[[1, 2, 5, 3], [1, 0, 2, 3], [3, 0, 4, 2]]),
        '╚' => Double(&[[1, 0, 2, 4], [1, 3, 5, 4], [3, 0, 4, 2], [3, 1, 5, 2]]),
        '╛' => Double(&[[2, 0, 3, 4], [0, 3, 3, 4], [0, 1, 2, 2]]),
        '╜' => Double(&[[0, 2, 4, 3], [3, 0, 4, 3], [1, 0, 2, 2]]),
        '╝' => Double(&[[3, 0, 4, 4], [0, 3, 4, 4], [1, 0, 2, 2], [0, 1, 2, 2]]),
        '╞' => Double(&[[2, 0, 3, 5], [3, 1, 5, 2], [3, 3, 5, 4]]),
        '╟' => Double(&[[1, 0, 2, 5], [3, 0, 4, 5], [4, 2, 5, 3]]),
        '╠' => Double(&[
            [1, 0, 2, 5],
            [3, 0, 4, 2],
            [3, 1, 5, 2],
            [3, 3, 4, 5],
            [3, 3, 5, 4],
        ]),
        '╡' => Double(&[[2, 0, 3, 5], [0, 1, 2, 2], [0, 3, 2, 4]]),
        '╢' => Double(&[[1, 0, 2, 5], [3, 0, 4, 5], [0, 2, 1, 3]]),
        '╣' => Double(&[
            [3, 0, 4, 5],
            [1, 0, 2, 2],
            [0, 1, 2, 2],
            [1, 3, 2, 5],
            [0, 3, 2, 4],
        ]),
        '╤' => Double(&[[0, 1, 5, 2], [0, 3, 5, 4], [2, 4, 3, 5]]),
        '╥' => Double(&[[0, 2, 5, 3], [1, 3, 2, 5], [3, 3, 4, 5]]),
        '╦' => Double(&[
            [0, 1, 5, 2],
            [0, 3, 2, 4],
            [1, 3, 2, 5],
            [3, 3, 5, 4],
            [3, 3, 4, 5],
        ]),
        '╧' => Double(&[[0, 1, 5, 2], [0, 3, 5, 4], [2, 0, 3, 1]]),
        '╨' => Double(&[[0, 2, 5, 3], [1, 0, 2, 2], [3, 0, 4, 2]]),
        '╩' => Double(&[
            [0, 3, 5, 4],
            [0, 1, 2, 2],
            [1, 0, 2, 2],
            [3, 1, 5, 2],
            [3, 0, 4, 2],
        ]),
        '╪' => Double(&[[0, 1, 5, 2], [0, 3, 5, 4], [2, 0, 3, 5]]),
        '╫' => Double(&[[1, 0, 2, 5], [3, 0, 4, 5], [0, 2, 5, 3]]),
        '╬' => Double(&[
            [0, 1, 2, 2],
            [1, 0, 2, 2],
            [3, 1, 5, 2],
            [3, 0, 4, 2],
            [0, 3, 2, 4],
            [1, 3, 2, 5],
            [3, 3, 5, 4],
            [3, 3, 4, 5],
        ]),
        '╭' => Arc(Corner {
            right: true,
            down: true,
        }),
        '╮' => Arc(Corner {
            right: false,
            down: true,
        }),
        '╯' => Arc(Corner {
            right: false,
            down: false,
        }),
        '╰' => Arc(Corner {
            right: true,
            down: false,
        }),
        '╱' => BoxDrawing::Diagonal(Diagonal::Rising),
        '╲' => BoxDrawing::Diagonal(Diagonal::Falling),
        '╳' => BoxDrawing::Diagonal(Diagonal::Cross),
        '╴' => Arms([0, 0, 0, 1]),
        '╵' => Arms([1, 0, 0, 0]),
        '╶' => Arms([0, 1, 0, 0]),
        '╷' => Arms([0, 0, 1, 0]),
        '╸' => Arms([0, 0, 0, 2]),
        '╹' => Arms([2, 0, 0, 0]),
        '╺' => Arms([0, 2, 0, 0]),
        '╻' => Arms([0, 0, 2, 0]),
        '╼' => Arms([0, 2, 0, 1]),
        '╽' => Arms([1, 0, 2, 0]),
        '╾' => Arms([0, 1, 0, 2]),
        '╿' => Arms([2, 0, 1, 0]),
        _ => return None,
    };
    Some(shape)
}

/// A box drawing character's lines over `span` (spec.md 「罫線」).
fn box_lines(
    shape: BoxDrawing,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    span: [f32; 4],
    color: u32,
    out: &mut Vec<Instance>,
) {
    let [x, y, width, height] = span;
    let t = metrics.box_line as f32;
    let mut fill = |[x0, x1]: [f32; 2], [y0, y1]: [f32; 2]| {
        out.push(Instance::solid([x0, y0, x1 - x0, y1 - y0], color));
    };
    match shape {
        BoxDrawing::Arms(arms) => {
            let [up, right, down, left] = arms.map(|n| f32::from(n) * t);
            let [middle_x0, middle_x1] = band(x, width, up.max(down));
            let [middle_y0, middle_y1] = band(y, height, left.max(right));
            if up > 0.0 {
                fill(band(x, width, up), [y, middle_y1]);
            }
            if down > 0.0 {
                fill(band(x, width, down), [middle_y0, y + height]);
            }
            if left > 0.0 {
                fill([x, middle_x1], band(y, height, left));
            }
            if right > 0.0 {
                fill([middle_x0, x + width], band(y, height, right));
            }
        }
        BoxDrawing::Dashes(n, [up, right, _, _]) => {
            let s = f32::from(up.max(right)) * t;
            let end = |start: f32, length: f32, m: u8| {
                start + (length * f32::from(m) / f32::from(4 * n)).round()
            };
            for k in 0..n {
                let dash =
                    |start, length| [end(start, length, 4 * k + 1), end(start, length, 4 * k + 3)];
                if up > 0 {
                    fill(band(x, width, s), dash(y, height));
                } else {
                    fill(dash(x, width), band(y, height, s));
                }
            }
        }
        BoxDrawing::Double(rects) => {
            let stops = |start: f32, length: f32| {
                let [outer0, outer1] = band(start, length, 3.0 * t);
                let [inner0, inner1] = band(start, length, t);
                [start, outer0, inner0, inner1, outer1, start + length]
            };
            let (xs, ys) = (stops(x, width), stops(y, height));
            for &[left, top, right, bottom] in rects {
                fill([xs[left], xs[right]], [ys[top], ys[bottom]]);
            }
        }
        BoxDrawing::Arc(corner) => {
            let size = metrics.arc_size() as f32;
            let [x0, x1] = band(x, width, t);
            let [y0, y1] = band(y, height, t);
            let across = if corner.right {
                [x0 + size, x + width]
            } else {
                [x, x1 - size]
            };
            let along = if corner.down {
                [y0 + size, y + height]
            } else {
                [y, y1 - size]
            };
            fill(across, [y0, y1]);
            fill([x0, x1], along);
            let shape = Drawn::Curve {
                corner,
                width: width as u32,
            };
            if let Some(curve) = glyphs.drawn(shape) {
                out.push(place(&curve, metrics, span, color));
            }
        }
        BoxDrawing::Diagonal(diagonal) => {
            let shape = Drawn::Diagonal {
                lines: diagonal,
                width: width as u32,
            };
            if let Some(line) = glyphs.drawn(shape) {
                out.push(place(&line, metrics, span, color));
            }
        }
    }
}

/// The band `s` pixels thick through the middle of the `length` pixels from `start` (spec.md
/// 「罫線」).
pub fn band(start: f32, length: f32, s: f32) -> [f32; 2] {
    let from = start + ((length - s) / 2.0).round();
    [from, from + s]
}

/// The glyph with its advance centered on `span` (spec.md 「セルの位置」).
fn place(glyph: &Glyph, metrics: &Metrics, [x, y, width, _]: [f32; 4], color: u32) -> Instance {
    let pen = x + ((f64::from(width) - glyph.advance) / 2.0).round() as f32;
    let x = pen + glyph.offset.0 as f32;
    let y = y + (metrics.baseline + glyph.offset.1) as f32;
    Instance::image([x, y, glyph.atlas[2], glyph.atlas[3]], glyph, color)
}

/// A cell's colors after the defaults, reverse, and dim apply (spec.md 「色」).
#[derive(Clone, Copy)]
struct Colors {
    fg: u32,
    bg: u32,
    special: u32,
}

impl Colors {
    fn of(hl: &HlAttr, (fg, bg): (u32, u32)) -> Colors {
        let (mut fg, mut bg) = (hl.foreground.unwrap_or(fg), hl.background.unwrap_or(bg));
        if hl.reverse {
            (fg, bg) = (bg, fg);
        }
        if hl.dim {
            fg = halfway(fg, bg);
        }
        Colors {
            fg,
            bg,
            special: hl.special.unwrap_or(fg),
        }
    }
}

/// Each 8-bit channel's average of `a` and `b`, with halves rounded up (D25).
fn halfway(a: u32, b: u32) -> u32 {
    let channel = |shift: u32| (((a >> shift) & 0xff) + ((b >> shift) & 0xff)).div_ceil(2) << shift;
    channel(16) | channel(8) | channel(0)
}

pub fn rgba(color: u32) -> [f32; 4] {
    let channel = |shift: u32| ((color >> shift) & 0xff) as f32 / 255.0;
    [channel(16), channel(8), channel(0), 1.0]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::ops::Range;

    use neovim_gui_core::rpc::{Message, Value};

    use super::*;
    use crate::font::{self, Bitmap};

    const METRICS: Metrics = Metrics {
        cell: (10, 20),
        padding: 0.0,
        baseline: 15,
        underline: 17,
        strikethrough: 11,
        thickness: 1,
        box_line: 1,
    };

    /// Hands out a 6x14 image per text, in an atlas row for its style, even for a space, so a
    /// frame that asks for one shows it. The advance comes from the table, or 10 (one cell). The
    /// undercurl and the images that the GUI draws are the real ones for `metrics`, at a made-up
    /// place in the atlas.
    struct FakeGlyphs {
        advances: Vec<(&'static str, f64)>,
        metrics: Metrics,
        drawn_images: bool,
    }

    impl Glyphs for FakeGlyphs {
        fn glyph(&mut self, text: &str, bold: bool, italic: bool) -> Option<Glyph> {
            let advance = self
                .advances
                .iter()
                .find(|(t, _)| *t == text)
                .map_or(10.0, |(_, advance)| *advance);
            let style = u8::from(bold) + 2 * u8::from(italic);
            Some(Glyph {
                atlas: [100.0, 200.0 + 100.0 * f32::from(style), 6.0, 14.0],
                offset: (2, -12),
                advance,
                color: text == "😀",
            })
        }

        fn drawn(&mut self, shape: Drawn) -> Option<Glyph> {
            self.drawn_images.then(|| drawn_image(&self.metrics, shape))
        }

        fn undercurl(&mut self) -> Option<Glyph> {
            font::undercurl(&self.metrics).map(|wave| image(wave, [300.0, 0.0]))
        }
    }

    fn glyphs(metrics: Metrics) -> FakeGlyphs {
        FakeGlyphs {
            advances: vec![("あ", 16.0), ("😀", 22.0)],
            metrics,
            drawn_images: true,
        }
    }

    fn image(bitmap: Bitmap, [x, y]: [f32; 2]) -> Glyph {
        Glyph {
            atlas: [x, y, bitmap.width as f32, bitmap.height as f32],
            offset: bitmap.offset,
            advance: bitmap.advance,
            color: false,
        }
    }

    /// The real image of `shape`, at an atlas x for its shape and an atlas y for its width.
    fn drawn_image(metrics: &Metrics, shape: Drawn) -> Glyph {
        let (spot, width, bitmap) = match shape {
            Drawn::Curve { corner, width } => (
                2 * u8::from(corner.right) + u8::from(corner.down),
                width,
                font::arc(corner, width, metrics),
            ),
            Drawn::Diagonal { lines, width } => (
                4 + lines as u8,
                width,
                font::diagonal(lines, width, metrics),
            ),
        };
        let bitmap = bitmap.expect("CoreGraphics draws the image");
        image(bitmap, [100.0 * f32::from(spot), width as f32])
    }

    fn curve(metrics: &Metrics, width: u32, right: bool, down: bool) -> [f32; 4] {
        let corner = Corner { right, down };
        drawn_image(metrics, Drawn::Curve { corner, width }).atlas
    }

    fn diagonal(metrics: &Metrics, lines: Diagonal, width: u32) -> [f32; 4] {
        drawn_image(metrics, Drawn::Diagonal { lines, width }).atlas
    }

    fn str(s: &str) -> Value {
        Value::Str(s.to_owned())
    }

    fn int(n: i64) -> Value {
        Value::Int(n)
    }

    fn map(entries: &[(&str, Value)]) -> Value {
        Value::Map(entries.iter().map(|(k, v)| (str(k), v.clone())).collect())
    }

    /// One redraw notification: each event is a name and its argument lists.
    fn redraw(events: Vec<(&str, Vec<Vec<Value>>)>) -> Message {
        let batch = |(name, calls): (&str, Vec<Vec<Value>>)| {
            Value::Array(
                std::iter::once(str(name))
                    .chain(calls.into_iter().map(Value::Array))
                    .collect(),
            )
        };
        Message::Notification {
            method: "redraw".to_owned(),
            params: events.into_iter().map(batch).collect(),
        }
    }

    /// A 4x2 grid with the given default colors, hl definitions, and row-0 cells. The cursor is
    /// hidden by busy_start, so a test sees the cells alone until it sends busy_stop.
    fn ui(defaults: (u32, u32, u32), hls: Vec<(i64, Value)>, cells: Vec<Value>) -> Ui {
        let mut ui = Ui::new();
        let (fg, bg, sp) = defaults;
        let colors = vec![
            int(fg.into()),
            int(bg.into()),
            int(sp.into()),
            int(-1),
            int(-1),
        ];
        let hls = hls
            .into_iter()
            .map(|(id, attr)| vec![int(id), attr, map(&[]), Value::Array(vec![])])
            .collect();
        let line = vec![
            int(1),
            int(0),
            int(0),
            Value::Array(cells),
            Value::Bool(false),
        ];
        ui.handle(&redraw(vec![
            ("grid_resize", vec![vec![int(1), int(4), int(2)]]),
            ("default_colors_set", vec![colors]),
            ("hl_attr_define", hls),
            ("grid_line", vec![line]),
            ("busy_start", vec![vec![]]),
            ("flush", vec![vec![]]),
        ]));
        ui
    }

    /// Shows the cursor at (row, col) in the mode_info entry `mode_idx`, as nvim's defaults do:
    /// 0 is block, 1 is vertical 25, and 2 is horizontal 20. Entry 3 is a block with attr_id 5.
    fn cursor_at(ui: &mut Ui, (row, col): (i64, i64), mode_idx: i64) {
        ui.handle(&redraw(vec![
            ("mode_info_set", vec![vec![Value::Bool(true), modes()]]),
            ("mode_change", vec![vec![str("any"), int(mode_idx)]]),
            ("grid_cursor_goto", vec![vec![int(1), int(row), int(col)]]),
            ("busy_stop", vec![vec![]]),
            ("flush", vec![vec![]]),
        ]));
    }

    fn modes() -> Value {
        let entry = |shape: &str, percentage: i64, attr_id: i64| {
            map(&[
                ("cursor_shape", str(shape)),
                ("cell_percentage", int(percentage)),
                ("attr_id", int(attr_id)),
            ])
        };
        Value::Array(vec![
            entry("block", 0, 0),
            entry("vertical", 25, 0),
            entry("horizontal", 20, 0),
            entry("block", 0, 5),
        ])
    }

    /// What the cursor adds to the frame: the frame minus the same frame under busy_start.
    fn cursor_of(ui: &mut Ui) -> Vec<(Kind, [f32; 4], [f32; 4])> {
        let shown = build(ui, &METRICS, &mut glyphs(METRICS));
        ui.handle(&redraw(vec![
            ("busy_start", vec![vec![]]),
            ("flush", vec![vec![]]),
        ]));
        let hidden = build(ui, &METRICS, &mut glyphs(METRICS));
        ui.handle(&redraw(vec![
            ("busy_stop", vec![vec![]]),
            ("flush", vec![vec![]]),
        ]));
        assert_eq!(
            shown[..hidden.len()],
            hidden,
            "the cursor comes after everything else"
        );
        shown[hidden.len()..]
            .iter()
            .map(|i| (i.kind, i.rect, i.color))
            .collect()
    }

    fn cell(text: &str, hl: i64) -> Value {
        Value::Array(vec![str(text), int(hl)])
    }

    fn of_kind(frame: &[Instance], kind: Kind) -> Vec<Instance> {
        frame.iter().copied().filter(|i| i.kind == kind).collect()
    }

    const DEFAULTS: (u32, u32, u32) = (0xe0e0e0, 0x202020, 0xff00ff);

    #[test]
    fn colors_fill_from_the_defaults_and_reverse_swaps_them() {
        let ui = ui(
            DEFAULTS,
            vec![
                (1, map(&[("foreground", int(0xff0000))])),
                (
                    2,
                    map(&[
                        ("background", int(0x00ff00)),
                        ("reverse", Value::Bool(true)),
                    ]),
                ),
                (3, map(&[("reverse", Value::Bool(true))])),
            ],
            vec![cell("a", 1), cell("b", 2), cell("c", 3), cell("d", 0)],
        );
        let frame = build(&ui, &METRICS, &mut glyphs(METRICS));

        // Only cells whose background differs from the default get a rect (R4.6).
        let backgrounds: Vec<_> = of_kind(&frame, Kind::Solid)
            .iter()
            .map(|i| (i.rect, i.color))
            .collect();
        assert_eq!(
            backgrounds,
            [
                ([10.0, 0.0, 10.0, 20.0], rgba(0xe0e0e0)),
                ([20.0, 0.0, 10.0, 20.0], rgba(0xe0e0e0)),
            ]
        );
        let glyphs: Vec<_> = of_kind(&frame, Kind::Mask)
            .iter()
            .map(|i| (i.rect[0], i.color))
            .collect();
        assert_eq!(
            glyphs,
            [
                (2.0, rgba(0xff0000)),
                (12.0, rgba(0x00ff00)),
                (22.0, rgba(0x202020)),
                (32.0, rgba(0xe0e0e0)),
            ]
        );
    }

    #[test]
    fn lines_use_special_or_else_the_reversed_foreground() {
        let underline = ("underline", Value::Bool(true));
        let undercurl = ("undercurl", Value::Bool(true));
        let ui = ui(
            DEFAULTS,
            vec![
                (1, map(&[("foreground", int(0xff0000)), underline.clone()])),
                (2, map(&[undercurl, ("special", int(0x0000ff))])),
                (3, map(&[("reverse", Value::Bool(true)), underline])),
                (
                    4,
                    map(&[
                        ("strikethrough", Value::Bool(true)),
                        ("special", int(0x0000ff)),
                    ]),
                ),
            ],
            vec![cell("a", 1), cell("b", 2), cell("c", 3), cell("d", 4)],
        );
        let frame = build(&ui, &METRICS, &mut glyphs(METRICS));

        let lines: Vec<_> = frame
            .iter()
            .filter(|i| i.rect[3] != 20.0 && i.rect[2] == 10.0)
            .map(|i| (i.kind, i.rect, i.color))
            .collect();
        assert_eq!(
            lines,
            [
                // The default special color (0xff00ff) never shows.
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], rgba(0xff0000)),
                // The wave's image is 6 pixels high, centered on the underline at 17.5.
                (Kind::Mask, [10.0, 15.0, 10.0, 6.0], rgba(0x0000ff)),
                (Kind::Solid, [20.0, 17.0, 10.0, 1.0], rgba(0x202020)),
                // Strikethrough takes the foreground, not special.
                (Kind::Solid, [30.0, 11.0, 10.0, 1.0], rgba(0xe0e0e0)),
            ]
        );
        // Lines come after every glyph.
        let last_glyph = frame.iter().rposition(|i| i.rect[3] == 14.0).unwrap();
        let first_line = frame.iter().position(|i| i.rect[3] < 14.0).unwrap();
        assert!(last_glyph < first_line);
    }

    #[test]
    fn dim_mixes_the_foreground_half_and_half_with_the_background() {
        let dim = ("dim", Value::Bool(true));
        let underline = ("underline", Value::Bool(true));
        let ui = ui(
            DEFAULTS,
            vec![
                (1, map(&[("dim", Value::Bool(true))])),
                (
                    2,
                    map(&[
                        dim.clone(),
                        ("foreground", int(0xff0000)),
                        ("background", int(0x0000ff)),
                    ]),
                ),
                (
                    3,
                    map(&[
                        dim.clone(),
                        ("reverse", Value::Bool(true)),
                        underline.clone(),
                    ]),
                ),
                (4, map(&[dim, ("special", int(0x00ff00)), underline])),
            ],
            vec![cell("a", 1), cell("b", 2), cell("c", 3), cell("d", 4)],
        );
        let frame = build(&ui, &METRICS, &mut glyphs(METRICS));

        let glyphs: Vec<_> = of_kind(&frame, Kind::Mask)
            .iter()
            .map(|i| (i.rect[0], i.color))
            .collect();
        assert_eq!(
            glyphs,
            [
                // 0xe0 and 0x20 average to 0x80.
                (2.0, rgba(0x808080)),
                // 0xff and 0x00 average to 127.5, which rounds up.
                (12.0, rgba(0x800080)),
                // Reverse comes first, so 0x202020 mixes with 0xe0e0e0.
                (22.0, rgba(0x808080)),
                (32.0, rgba(0x808080)),
            ]
        );
        // The backgrounds stay, the underline takes the glyph's color, and special stays.
        let solids: Vec<_> = of_kind(&frame, Kind::Solid)
            .iter()
            .map(|i| (i.rect, i.color))
            .collect();
        assert_eq!(
            solids,
            [
                ([10.0, 0.0, 10.0, 20.0], rgba(0x0000ff)),
                ([20.0, 0.0, 10.0, 20.0], rgba(0xe0e0e0)),
                ([20.0, 17.0, 10.0, 1.0], rgba(0x808080)),
                ([30.0, 17.0, 10.0, 1.0], rgba(0x00ff00)),
            ]
        );
    }

    #[test]
    fn bold_and_italic_of_the_cells_hl_pick_the_glyph() {
        let on = Value::Bool(true);
        let hls = vec![
            (1, map(&[("bold", on.clone())])),
            (2, map(&[("italic", on.clone())])),
            (3, map(&[("bold", on.clone()), ("italic", on)])),
            (5, map(&[("foreground", int(0x111111))])),
        ];
        let cells = vec![cell("a", 0), cell("b", 1), cell("c", 2), cell("d", 3)];
        let mut ui = ui(DEFAULTS, hls, cells);
        let atlas_rows = |ui: &Ui| -> Vec<f32> {
            let frame = build(ui, &METRICS, &mut glyphs(METRICS));
            of_kind(&frame, Kind::Mask)
                .iter()
                .map(|i| i.atlas[1])
                .collect()
        };
        assert_eq!(atlas_rows(&ui), [200.0, 300.0, 400.0, 500.0]);
        // The Block cursor redraws d in the cell's style. cursor_hl is neither bold nor italic.
        cursor_at(&mut ui, (0, 3), 3);
        assert_eq!(atlas_rows(&ui), [200.0, 300.0, 400.0, 500.0, 500.0]);
    }

    #[test]
    fn conceal_hides_the_glyph_but_keeps_the_background_and_lines() {
        let conceal = ("conceal", Value::Bool(true));
        let hls = vec![
            (
                1,
                map(&[
                    conceal.clone(),
                    ("background", int(0x00ff00)),
                    ("underline", Value::Bool(true)),
                ]),
            ),
            (
                5,
                map(&[
                    conceal,
                    ("foreground", int(0x111111)),
                    ("background", int(0x00ffff)),
                ]),
            ),
        ];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell("b", 0)]);
        let frame = build(&ui, &METRICS, &mut glyphs(METRICS));

        let glyphs: Vec<_> = of_kind(&frame, Kind::Mask)
            .iter()
            .map(|i| (i.rect[0], i.color))
            .collect();
        assert_eq!(glyphs, [(12.0, rgba(0xe0e0e0))]);
        assert_eq!(
            kinds_rects_colors(&of_kind(&frame, Kind::Solid)),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(0x00ff00)),
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], rgba(0xe0e0e0)),
            ]
        );

        // The Block cursor does not draw the concealed glyph again.
        cursor_at(&mut ui, (0, 0), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(0xe0e0e0))]
        );
        cursor_at(&mut ui, (0, 0), 3);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(0x00ffff))]
        );
        // The cell's hl decides, not cursor_hl.
        cursor_at(&mut ui, (0, 1), 3);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0x00ffff)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(0x111111)),
            ]
        );
    }

    #[test]
    fn overline_runs_along_the_cell_top_in_the_reversed_foreground() {
        let metrics = Metrics {
            thickness: 2,
            ..METRICS
        };
        let overline = ("overline", Value::Bool(true));
        let ui = ui(
            DEFAULTS,
            vec![
                (1, map(&[("overline", Value::Bool(true))])),
                (
                    2,
                    map(&[
                        overline.clone(),
                        ("foreground", int(0xff0000)),
                        ("reverse", Value::Bool(true)),
                    ]),
                ),
                (3, map(&[overline, ("special", int(0x0000ff))])),
            ],
            vec![cell("a", 1), cell("b", 2), cell("c", 3), cell("d", 0)],
        );
        let frame = build(&ui, &metrics, &mut glyphs(metrics));

        assert_eq!(
            kinds_rects_colors(&of_kind(&frame, Kind::Solid)),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                (Kind::Solid, [0.0, 0.0, 10.0, 2.0], rgba(0xe0e0e0)),
                // Reverse swaps first, so the line takes the default background.
                (Kind::Solid, [10.0, 0.0, 10.0, 2.0], rgba(0x202020)),
                // Like strikethrough, it takes the foreground, not special.
                (Kind::Solid, [20.0, 0.0, 10.0, 2.0], rgba(0xe0e0e0)),
            ]
        );
    }

    #[test]
    fn a_wide_cell_centers_its_glyph_on_two_cells() {
        let ui = ui(
            DEFAULTS,
            vec![],
            vec![cell("あ", 0), cell("", 0), cell("😀", 0), cell("", 0)],
        );
        let frame = build(&ui, &METRICS, &mut glyphs(METRICS));

        let glyphs: Vec<_> = frame.iter().map(|i| (i.kind, i.rect)).collect();
        assert_eq!(
            glyphs,
            [
                // あ advances 16 in a 20-pixel span: the pen moves 2, the image 2 more.
                (Kind::Mask, [4.0, -12.0 + 15.0, 6.0, 14.0]),
                // 😀 advances 22, wider than its span: the pen moves back 1.
                (Kind::Color, [21.0, 3.0, 6.0, 14.0]),
            ]
        );
    }

    #[test]
    fn every_cell_has_the_same_size_after_the_padding() {
        let metrics = Metrics {
            cell: (7, 15),
            padding: 12.0,
            ..METRICS
        };
        let ui = grid(map(&[("background", int(0x00ff00))]), &["   ", "   "]);
        let rects: Vec<_> = build(&ui, &metrics, &mut glyphs(metrics))
            .iter()
            .map(|i| i.rect)
            .collect();
        let want: Vec<_> = [12.0, 27.0]
            .into_iter()
            .flat_map(|y| [12.0, 19.0, 26.0].map(|x| [x, y, 7.0, 15.0]))
            .collect();
        assert_eq!(rects, want);
    }

    #[test]
    fn each_cursor_shape_covers_its_share_of_the_cell() {
        let hls = vec![(1, map(&[("foreground", int(0xff0000))]))];
        let cells = vec![cell("a", 1), cell("b", 1), cell("c", 1), cell("d", 1)];
        let mut ui = ui(DEFAULTS, hls, cells);

        // With cursor_hl None, the rect takes the cell's foreground and the glyph its background.
        cursor_at(&mut ui, (0, 1), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(0x202020)),
            ]
        );
        cursor_at(&mut ui, (0, 1), 1);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [10.0, 0.0, 3.0, 20.0], rgba(0xff0000))]
        );
        cursor_at(&mut ui, (0, 1), 2);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [10.0, 16.0, 10.0, 4.0], rgba(0xff0000))]
        );
    }

    #[test]
    fn block_and_horizontal_cover_both_halves_of_a_wide_cell() {
        let cells = vec![cell("あ", 0), cell("", 0), cell("x", 0), cell("y", 0)];
        let mut ui = ui(DEFAULTS, vec![], cells);

        cursor_at(&mut ui, (0, 0), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 20.0], rgba(0xe0e0e0)),
                (Kind::Mask, [4.0, 3.0, 6.0, 14.0], rgba(0x202020)),
            ]
        );
        cursor_at(&mut ui, (0, 0), 2);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 16.0, 20.0, 4.0], rgba(0xe0e0e0))]
        );
        // Vertical stays a share of one cell.
        cursor_at(&mut ui, (0, 0), 1);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 0.0, 3.0, 20.0], rgba(0xe0e0e0))]
        );
    }

    #[test]
    fn cursor_hl_colors_the_cursor_by_the_color_rules() {
        let hls = vec![
            (1, map(&[("foreground", int(0xff0000))])),
            (
                5,
                map(&[("foreground", int(0x111111)), ("background", int(0x00ffff))]),
            ),
        ];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell(" ", 1)]);

        cursor_at(&mut ui, (0, 0), 3);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(0x00ffff)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(0x111111)),
            ]
        );
        // A space has no glyph to draw again.
        cursor_at(&mut ui, (0, 1), 3);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0x00ffff))]
        );
    }

    #[test]
    fn a_color_glyph_under_the_block_keeps_its_colors() {
        let cells = vec![cell("😀", 0), cell("", 0)];
        let mut ui = ui(DEFAULTS, vec![], cells);
        cursor_at(&mut ui, (0, 0), 0);
        let cursor = cursor_of(&mut ui);
        assert_eq!(cursor.len(), 2);
        assert_eq!(cursor[1].0, Kind::Color);
    }

    #[test]
    fn busy_and_an_outside_position_hide_the_cursor() {
        let mut ui = ui(DEFAULTS, vec![], vec![cell("a", 0)]);
        let hidden = build(&ui, &METRICS, &mut glyphs(METRICS));
        cursor_at(&mut ui, (0, 0), 0);
        assert_eq!(
            build(&ui, &METRICS, &mut glyphs(METRICS)).len(),
            hidden.len() + 2
        );
        // The cursor can sit past the grid between a grid_resize and the next grid_cursor_goto.
        cursor_at(&mut ui, (5, 9), 0);
        assert_eq!(build(&ui, &METRICS, &mut glyphs(METRICS)), hidden);
    }

    #[test]
    fn a_cursor_hl_with_blend_100_hides_the_cursor() {
        let with_blend = |blend: i64| {
            let hls = vec![(
                5,
                map(&[("background", int(0x00ffff)), ("blend", int(blend))]),
            )];
            let mut ui = ui(DEFAULTS, hls, vec![cell("a", 0), cell("b", 5)]);
            cursor_at(&mut ui, (0, 0), 3);
            ui
        };

        let mut ui = with_blend(100);
        assert_eq!(cursor_of(&mut ui), []);
        // A grid cell ignores blend, so b still draws its background and glyph.
        let cells = build(&ui, &METRICS, &mut glyphs(METRICS));
        assert_eq!(
            kinds_rects_colors(&cells),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0x00ffff)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(0xe0e0e0)),
                (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(0xe0e0e0)),
            ]
        );

        let mut ui = with_blend(99);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(0x00ffff)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], rgba(0xe0e0e0)),
            ]
        );
    }

    fn kinds_rects_colors(frame: &[Instance]) -> Vec<(Kind, [f32; 4], [f32; 4])> {
        frame.iter().map(|i| (i.kind, i.rect, i.color)).collect()
    }

    #[test]
    fn a_block_element_fills_eighths_of_its_cell_in_the_foreground() {
        let metrics = Metrics {
            cell: (13, 33),
            ..METRICS
        };
        let red_bold_italic = map(&[
            ("foreground", int(0xff0000)),
            ("bold", Value::Bool(true)),
            ("italic", Value::Bool(true)),
        ]);
        let ui = ui(
            DEFAULTS,
            vec![(1, red_bold_italic)],
            vec![cell("▙", 1), cell("▕", 1), cell("▌", 1), cell("", 1)],
        );
        let red = rgba(0xff0000);
        assert_eq!(
            kinds_rects_colors(&build(&ui, &metrics, &mut glyphs(metrics))),
            [
                (Kind::Solid, [0.0, 0.0, 7.0, 33.0], red),
                (Kind::Solid, [7.0, 17.0, 6.0, 16.0], red),
                (Kind::Solid, [24.0, 0.0, 2.0, 33.0], red),
                (Kind::Solid, [26.0, 0.0, 13.0, 33.0], red),
            ]
        );
    }

    #[test]
    fn block_elements_in_neighboring_cells_meet_with_no_gap_or_overlap() {
        let metrics = Metrics {
            cell: (7, 17),
            ..METRICS
        };
        let mut ui = ui(
            DEFAULTS,
            vec![],
            vec![cell("▐", 0), cell("▌", 0), cell("▄", 0)],
        );
        let below = Value::Array(vec![cell("▀", 0)]);
        let line = vec![int(1), int(1), int(2), below, Value::Bool(false)];
        ui.handle(&redraw(vec![
            ("grid_line", vec![line]),
            ("flush", vec![vec![]]),
        ]));
        let rects: Vec<_> = build(&ui, &metrics, &mut glyphs(metrics))
            .iter()
            .map(|i| i.rect)
            .collect();
        assert_eq!(
            rects,
            [
                [4.0, 0.0, 3.0, 17.0],
                [7.0, 0.0, 4.0, 17.0],
                [14.0, 9.0, 7.0, 8.0],
                [14.0, 17.0, 7.0, 9.0],
            ]
        );
    }

    #[test]
    fn shades_cover_the_cell_in_the_foreground_at_their_opacity() {
        let white = map(&[("foreground", int(0xffffff))]);
        let ui = ui(
            DEFAULTS,
            vec![(1, white)],
            vec![cell("░", 1), cell("▒", 1), cell("▓", 1)],
        );
        assert_eq!(
            kinds_rects_colors(&build(&ui, &METRICS, &mut glyphs(METRICS))),
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], [0.25; 4]),
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], [0.5; 4]),
                (Kind::Solid, [20.0, 0.0, 10.0, 20.0], [0.75; 4]),
            ]
        );
    }

    #[test]
    fn the_block_cursor_redraws_a_block_element_in_its_foreground() {
        let hls = vec![(1, map(&[("foreground", int(0xff0000))]))];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell("▞", 1)]);
        cursor_at(&mut ui, (0, 1), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                (Kind::Solid, [15.0, 0.0, 5.0, 10.0], rgba(0x202020)),
                (Kind::Solid, [10.0, 10.0, 5.0, 10.0], rgba(0x202020)),
            ]
        );
    }

    #[test]
    fn a_block_element_with_a_zero_width_character_draws_the_glyph() {
        let ui = ui(DEFAULTS, vec![], vec![cell("█\u{301}", 0), cell("█", 0)]);
        let drawn: Vec<_> = build(&ui, &METRICS, &mut glyphs(METRICS))
            .iter()
            .map(|i| (i.kind, i.rect))
            .collect();
        assert_eq!(
            drawn,
            [
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0]),
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0]),
            ]
        );
    }

    fn grid(attr: Value, rows: &[&str]) -> Ui {
        let mut ui = ui(DEFAULTS, vec![(1, attr)], vec![]);
        let cols = rows
            .iter()
            .map(|row| row.chars().count())
            .max()
            .unwrap_or(0);
        let lines = rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                let cells = row.chars().map(|c| cell(&c.to_string(), 1)).collect();
                vec![
                    int(1),
                    int(r as i64),
                    int(0),
                    Value::Array(cells),
                    Value::Bool(false),
                ]
            })
            .collect();
        let size = vec![int(1), int(cols as i64), int(rows.len() as i64)];
        ui.handle(&redraw(vec![
            ("grid_resize", vec![size]),
            ("grid_line", lines),
            ("flush", vec![vec![]]),
        ]));
        ui
    }

    fn pixels(xs: Range<i32>, ys: Range<i32>) -> BTreeSet<(i32, i32)> {
        xs.flat_map(|x| ys.clone().map(move |y| (x, y))).collect()
    }

    fn solid_pixels(frame: &[Instance], color: u32) -> BTreeSet<(i32, i32)> {
        let mut covered = BTreeSet::new();
        for i in of_kind(frame, Kind::Solid) {
            assert_eq!(i.color, rgba(color), "{i:?}");
            assert!(i.rect.iter().all(|v| v.fract() == 0.0), "{i:?}");
            let [x, y, width, height] = i.rect.map(|v| v as i32);
            covered.extend(pixels(x..x + width, y..y + height));
        }
        covered
    }

    #[test]
    fn a_vertical_line_runs_through_every_row_whatever_bold_and_italic() {
        let red_bold_italic = map(&[
            ("foreground", int(0xff0000)),
            ("bold", Value::Bool(true)),
            ("italic", Value::Bool(true)),
        ]);
        let ui = grid(red_bold_italic, &["│", "│"]);
        for (t, band) in [(1, 6..7), (2, 6..8)] {
            let metrics = Metrics {
                cell: (13, 33),
                box_line: t,
                ..METRICS
            };
            let frame = build(&ui, &metrics, &mut glyphs(metrics));
            assert_eq!(
                solid_pixels(&frame, 0xff0000),
                pixels(band, 0..66),
                "t = {t}"
            );
        }
    }

    const ARMS: &str = "
        ─ .l.l  ━ .h.h  │ l.l.  ┃ h.h.  ┌ .ll.  ┍ .hl.  ┎ .lh.  ┏ .hh.
        ┐ ..ll  ┑ ..lh  ┒ ..hl  ┓ ..hh  └ ll..  ┕ lh..  ┖ hl..  ┗ hh..
        ┘ l..l  ┙ l..h  ┚ h..l  ┛ h..h  ├ lll.  ┝ lhl.  ┞ hll.  ┟ llh.
        ┠ hlh.  ┡ hhl.  ┢ lhh.  ┣ hhh.  ┤ l.ll  ┥ l.lh  ┦ h.ll  ┧ l.hl
        ┨ h.hl  ┩ h.lh  ┪ l.hh  ┫ h.hh  ┬ .lll  ┭ .llh  ┮ .hll  ┯ .hlh
        ┰ .lhl  ┱ .lhh  ┲ .hhl  ┳ .hhh  ┴ ll.l  ┵ ll.h  ┶ lh.l  ┷ lh.h
        ┸ hl.l  ┹ hl.h  ┺ hh.l  ┻ hh.h  ┼ llll  ┽ lllh  ┾ lhll  ┿ lhlh
        ╀ hlll  ╁ llhl  ╂ hlhl  ╃ hllh  ╄ hhll  ╅ llhh  ╆ lhhl  ╇ hhlh
        ╈ lhhh  ╉ hlhh  ╊ hhhl  ╋ hhhh  ═ .d.d  ║ d.d.  ╒ .dl.  ╓ .ld.
        ╔ .dd.  ╕ ..ld  ╖ ..dl  ╗ ..dd  ╘ ld..  ╙ dl..  ╚ dd..  ╛ l..d
        ╜ d..l  ╝ d..d  ╞ ldl.  ╟ dld.  ╠ ddd.  ╡ l.ld  ╢ d.dl  ╣ d.dd
        ╤ .dld  ╥ .ldl  ╦ .ddd  ╧ ld.d  ╨ dl.l  ╩ dd.d  ╪ ldld  ╫ dldl
        ╬ dddd  ╭ .ll.  ╮ ..ll  ╯ l..l  ╰ ll..  ╴ ...l  ╵ l...  ╶ .l..
        ╷ ..l.  ╸ ...h  ╹ h...  ╺ .h..  ╻ ..h.  ╼ .h.l  ╽ l.h.  ╾ .l.h
        ╿ h.l.
    ";

    #[test]
    fn each_line_reaches_the_cell_edges_in_exactly_the_band_of_its_arm() {
        let padding = 12;
        for cell in [(12, 21), (13, 26)] {
            let (width, height) = (cell.0 as i32, cell.1 as i32);
            let (x0, y0) = (padding, padding);
            let (x1, y1) = (x0 + width, y0 + height);
            for t in [1, 2] {
                let metrics = Metrics {
                    cell,
                    padding: f64::from(padding),
                    box_line: t,
                    ..METRICS
                };
                let band = |start: i32, length: i32, s: i32| {
                    let from = start + (f64::from(length - s) / 2.0).round() as i32;
                    from..from + s
                };
                let arm = |kind: char, start: i32, length: i32| -> BTreeSet<i32> {
                    match kind {
                        '.' => BTreeSet::new(),
                        'l' => band(start, length, t).collect(),
                        'h' => band(start, length, 2 * t).collect(),
                        'd' => {
                            let outer = band(start, length, 3 * t);
                            let inner = band(start, length, t);
                            outer.filter(|p| !inner.contains(p)).collect()
                        }
                        _ => unreachable!("{kind}"),
                    }
                };
                for entry in ARMS.split_whitespace().collect::<Vec<_>>().chunks(2) {
                    let &[c, kinds] = entry else { unreachable!() };
                    let ui = grid(map(&[]), &[c]);
                    let frame = build(&ui, &metrics, &mut glyphs(metrics));
                    let mut covered = solid_pixels(&frame, DEFAULTS.0);
                    // An arc's straight part can be 0 pixels long. Its square then reaches the
                    // edge, where the curve covers the band (spec.md 「罫線」).
                    for square in of_kind(&frame, Kind::Mask) {
                        let [left, top, size, _] = square.rect.map(|v| v as i32);
                        covered.extend(pixels(left..left + size, band(y0, height, t)));
                        covered.extend(pixels(band(x0, width, t), top..top + size));
                    }
                    let row = |y: i32| covered.iter().filter(|p| p.1 == y).map(|p| p.0).collect();
                    let col = |x: i32| covered.iter().filter(|p| p.0 == x).map(|p| p.1).collect();
                    let edges: Vec<BTreeSet<i32>> =
                        vec![row(y0), col(x1 - 1), row(y1 - 1), col(x0)];
                    let along = [(x0, width), (y0, height), (x0, width), (y0, height)];
                    let want: Vec<_> = kinds
                        .chars()
                        .zip(along)
                        .map(|(kind, (start, length))| arm(kind, start, length))
                        .collect();
                    assert_eq!(edges, want, "{c} in {cell:?} with t = {t}");
                }
            }
        }
    }

    #[test]
    fn lines_in_neighboring_cells_meet_with_no_gap() {
        let ui = grid(map(&[]), &["─┼", " │"]);
        for (t, across, down) in [(1, 8..9, 10..11), (2, 8..10, 10..12)] {
            let metrics = Metrics {
                cell: (7, 17),
                box_line: t,
                ..METRICS
            };
            let mut want = pixels(0..14, across);
            want.extend(pixels(down, 0..34));
            assert_eq!(
                solid_pixels(&build(&ui, &metrics, &mut glyphs(metrics)), DEFAULTS.0),
                want,
                "t = {t}"
            );
        }
    }

    #[test]
    fn dashes_cut_the_line_at_rounded_quarters_of_the_cell() {
        let metrics = Metrics {
            cell: (18, 33),
            ..METRICS
        };
        let ui = grid(map(&[]), &["┄╏"]);
        let mut want = BTreeSet::new();
        for xs in [2..5, 8..11, 14..17] {
            want.extend(pixels(xs, 16..17));
        }
        for ys in [4..12, 21..29] {
            want.extend(pixels(26..28, ys));
        }
        assert_eq!(
            solid_pixels(&build(&ui, &metrics, &mut glyphs(metrics)), DEFAULTS.0),
            want
        );
    }

    #[test]
    fn a_wide_box_drawing_character_centers_its_lines_on_both_cells() {
        let ui = ui(DEFAULTS, vec![], vec![cell("┼", 0), cell("", 0)]);
        let mut want = pixels(0..20, 10..11);
        want.extend(pixels(10..11, 0..20));
        assert_eq!(
            solid_pixels(&build(&ui, &METRICS, &mut glyphs(METRICS)), DEFAULTS.0),
            want
        );
    }

    #[test]
    fn the_block_cursor_redraws_a_box_drawing_character_in_its_foreground() {
        let hls = vec![(1, map(&[("foreground", int(0xff0000))]))];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell("╶", 1)]);
        cursor_at(&mut ui, (0, 1), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                (Kind::Solid, [15.0, 10.0, 5.0, 1.0], rgba(0x202020)),
            ]
        );
    }

    fn masks(frame: &[Instance]) -> Vec<([f32; 4], [f32; 4])> {
        of_kind(frame, Kind::Mask)
            .iter()
            .map(|i| (i.rect, i.atlas))
            .collect()
    }

    #[test]
    fn an_arc_puts_its_curve_on_the_bands_and_runs_straight_to_the_edges() {
        let metrics = Metrics {
            cell: (13, 33),
            ..METRICS
        };
        let red_bold_italic = map(&[
            ("foreground", int(0xff0000)),
            ("bold", Value::Bool(true)),
            ("italic", Value::Bool(true)),
        ]);
        let ui = grid(red_bold_italic, &["╭╮╯╰"]);
        let frame = build(&ui, &metrics, &mut glyphs(metrics));
        assert_eq!(
            masks(&frame),
            [
                ([6.0, 16.0, 6.0, 6.0], curve(&metrics, 13, true, true)),
                ([14.0, 16.0, 6.0, 6.0], curve(&metrics, 13, false, true)),
                ([27.0, 11.0, 6.0, 6.0], curve(&metrics, 13, false, false)),
                ([45.0, 11.0, 6.0, 6.0], curve(&metrics, 13, true, false)),
            ]
        );
        assert!(
            of_kind(&frame, Kind::Mask)
                .iter()
                .all(|i| i.color == rgba(0xff0000))
        );
        let mut want = BTreeSet::new();
        for (xs, ys) in [
            (12..13, 16..17),
            (6..7, 22..33),
            (13..14, 16..17),
            (19..20, 22..33),
            (26..27, 16..17),
            (32..33, 0..11),
            (51..52, 16..17),
            (45..46, 0..11),
        ] {
            want.extend(pixels(xs, ys));
        }
        assert_eq!(solid_pixels(&frame, 0xff0000), want);
    }

    #[test]
    fn a_wide_arc_keeps_the_square_of_one_cell() {
        let metrics = Metrics {
            cell: (13, 33),
            ..METRICS
        };
        let ui = ui(DEFAULTS, vec![], vec![cell("╭", 0), cell("", 0)]);
        let frame = build(&ui, &metrics, &mut glyphs(metrics));
        assert_eq!(
            masks(&frame),
            [([13.0, 16.0, 6.0, 6.0], curve(&metrics, 26, true, true))]
        );
        let mut want = pixels(19..26, 16..17);
        want.extend(pixels(13..14, 22..33));
        assert_eq!(solid_pixels(&frame, DEFAULTS.0), want);
    }

    fn no_drawn_images() -> FakeGlyphs {
        FakeGlyphs {
            drawn_images: false,
            ..glyphs(METRICS)
        }
    }

    #[test]
    fn an_arc_with_no_curve_image_draws_its_straight_parts() {
        let ui = grid(map(&[]), &["╯"]);
        let frame = build(&ui, &METRICS, &mut no_drawn_images());
        let mut want = pixels(0..1, 10..11);
        want.extend(pixels(5..6, 0..6));
        assert_eq!(solid_pixels(&frame, DEFAULTS.0), want);
        assert_eq!(frame.len(), 2);
    }

    #[test]
    fn a_rounded_box_meets_its_curves_with_no_gap() {
        let ui = grid(map(&[]), &["╭─╮", "│ │", "╰─╯"]);
        let size = 4;
        for (t, [left, right], [top, bottom]) in [(1, [4, 20], [8, 40]), (2, [3, 19], [7, 39])] {
            let metrics = Metrics {
                cell: (8, 16),
                box_line: t,
                ..METRICS
            };
            let frame = build(&ui, &metrics, &mut glyphs(metrics));
            let (right_end, bottom_end) = (right + t, bottom + t);
            let across = left + size..right_end - size;
            let along = top + size..bottom_end - size;
            let mut want = pixels(across.clone(), top..top + t);
            want.extend(pixels(across, bottom..bottom_end));
            want.extend(pixels(left..left + t, along.clone()));
            want.extend(pixels(right..right_end, along));
            assert_eq!(solid_pixels(&frame, DEFAULTS.0), want, "t = {t}");
            let squares: Vec<_> = masks(&frame).iter().map(|(rect, _)| *rect).collect();
            let square = |x: i32, y: i32| [x as f32, y as f32, size as f32, size as f32];
            assert_eq!(
                squares,
                [
                    square(left, top),
                    square(right_end - size, top),
                    square(left, bottom_end - size),
                    square(right_end - size, bottom_end - size),
                ],
                "t = {t}"
            );
        }
    }

    #[test]
    fn a_diagonal_is_its_image_for_the_cell_width_from_the_image_offset() {
        let metrics = Metrics {
            cell: (13, 33),
            padding: 12.0,
            ..METRICS
        };
        let ui = grid(map(&[]), &["╱╲╳", " ╱"]);
        // e = ceil(√(13² + 33²) / 26) = 2, so each image starts 2 pixels above its cell and is
        // 33 + 2e pixels high.
        assert_eq!(
            masks(&build(&ui, &metrics, &mut glyphs(metrics))),
            [
                (
                    [12.0, 10.0, 13.0, 37.0],
                    diagonal(&metrics, Diagonal::Rising, 13)
                ),
                (
                    [25.0, 10.0, 13.0, 37.0],
                    diagonal(&metrics, Diagonal::Falling, 13)
                ),
                (
                    [38.0, 10.0, 13.0, 37.0],
                    diagonal(&metrics, Diagonal::Cross, 13)
                ),
                (
                    [25.0, 43.0, 13.0, 37.0],
                    diagonal(&metrics, Diagonal::Rising, 13)
                ),
            ]
        );
    }

    #[test]
    fn a_wide_diagonal_is_its_image_for_both_cells_width() {
        let cells = vec![cell("╲", 0), cell("", 0), cell("╲", 0)];
        let ui = ui(DEFAULTS, vec![], cells);
        // Across 20 x 20 pixels, e = ceil(√(20² + 20²) / 40) = 1. Across 10 x 20, e = 2.
        assert_eq!(
            masks(&build(&ui, &METRICS, &mut glyphs(METRICS))),
            [
                (
                    [0.0, -1.0, 20.0, 22.0],
                    diagonal(&METRICS, Diagonal::Falling, 20)
                ),
                (
                    [20.0, -2.0, 10.0, 24.0],
                    diagonal(&METRICS, Diagonal::Falling, 10)
                ),
            ]
        );
    }

    #[test]
    fn a_diagonal_takes_the_foreground_whatever_bold_and_italic() {
        let green_bold_italic = map(&[
            ("foreground", int(0x00ff00)),
            ("bold", Value::Bool(true)),
            ("italic", Value::Bool(true)),
        ]);
        let hls = vec![
            (1, map(&[("foreground", int(0xff0000))])),
            (2, green_bold_italic),
        ];
        let ui = ui(DEFAULTS, hls, vec![cell("╳", 1), cell("╳", 2)]);
        let drawn: Vec<_> = build(&ui, &METRICS, &mut glyphs(METRICS))
            .iter()
            .map(|i| (i.kind, i.atlas, i.color))
            .collect();
        let cross = diagonal(&METRICS, Diagonal::Cross, 10);
        assert_eq!(
            drawn,
            [
                (Kind::Mask, cross, rgba(0xff0000)),
                (Kind::Mask, cross, rgba(0x00ff00)),
            ]
        );
    }

    #[test]
    fn a_diagonal_with_no_image_draws_nothing() {
        let ui = grid(map(&[]), &["╱╲╳"]);
        assert_eq!(build(&ui, &METRICS, &mut no_drawn_images()), []);
    }

    #[test]
    fn the_block_cursor_redraws_a_diagonal_in_its_foreground() {
        let hls = vec![(1, map(&[("foreground", int(0xff0000))]))];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell("╲", 1)]);
        cursor_at(&mut ui, (0, 1), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                (Kind::Mask, [10.0, -2.0, 10.0, 24.0], rgba(0x202020)),
            ]
        );
    }

    #[test]
    fn a_box_drawing_character_with_a_zero_width_character_draws_the_glyph() {
        let cells = vec![
            cell("╶\u{301}", 0),
            cell("╶", 0),
            cell("╱\u{301}", 0),
            cell("╱", 0),
        ];
        let ui = ui(DEFAULTS, vec![], cells);
        let drawn: Vec<_> = build(&ui, &METRICS, &mut glyphs(METRICS))
            .iter()
            .map(|i| (i.kind, i.rect))
            .collect();
        assert_eq!(
            drawn,
            [
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0]),
                (Kind::Solid, [15.0, 10.0, 5.0, 1.0]),
                (Kind::Mask, [22.0, 3.0, 6.0, 14.0]),
                (Kind::Mask, [30.0, -2.0, 10.0, 24.0]),
            ]
        );
    }
}
