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
    /// Opaque RGB in 0..=1, with alpha 1.
    pub color: [f32; 4],
    pub kind: Kind,
    _pad: [u32; 3],
}

/// Where the atlas keeps one image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// x, y, width, and height in atlas pixels.
    pub atlas: [f32; 4],
    /// From the pen on the baseline to the image's top left, in pixels. The undercurl's offset is
    /// from the cell's top left instead.
    pub offset: (i32, i32),
    /// The advance in pixels.
    pub advance: f64,
    pub color: bool,
}

pub trait Glyphs {
    /// The image of one cell's text, or None when it draws nothing, such as a space.
    fn glyph(&mut self, text: &str, bold: bool, italic: bool) -> Option<Glyph>;
    /// One cell of the undercurl wave, or None when it cannot be drawn.
    fn undercurl(&mut self) -> Option<Glyph>;
}

/// The font measured in pixels at one backing scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Cell width and height. Cell edges round to whole pixels (spec.md 「セルの位置」).
    pub cell: (f64, f64),
    /// The margin left of and above the grid, in whole pixels.
    pub padding: f64,
    /// From the cell's top edge.
    pub baseline: i32,
    /// The underline's top edge, from the cell's top edge.
    pub underline: i32,
    /// The strikethrough's top edge, from the cell's top edge.
    pub strikethrough: i32,
    /// The thickness of both lines, at least 1.
    pub thickness: i32,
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
            texts.extend(text(ui, metrics, glyphs, (row, col), colors.fg));
            let line = |top: i32| {
                let y = cell.y0 + top as f32;
                [cell.x0, y, cell.x1 - cell.x0, metrics.thickness as f32]
            };
            if hl.underline {
                lines.push(Instance::solid(line(metrics.underline), colors.special));
            }
            if hl.undercurl
                && let Some(wave) = glyphs.undercurl()
            {
                let y = cell.y0 + wave.offset.1 as f32;
                let rect = [cell.x0, y, cell.x1 - cell.x0, wave.atlas[3]];
                lines.push(Instance::image(rect, &wave, colors.special));
            }
            if hl.strikethrough {
                lines.push(Instance::solid(line(metrics.strikethrough), colors.fg));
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
    if ui.busy() || row >= rows || col >= cols {
        return Vec::new();
    }
    let (fg, bg, _) = ui.default_colors();
    let under = Colors::of(ui.hl(row, col), (fg, bg));
    let (cursor_fg, cursor_bg) = match ui.cursor_hl() {
        None => (under.bg, under.fg),
        Some(hl) => {
            let colors = Colors::of(hl, (fg, bg));
            (colors.fg, colors.bg)
        }
    };
    let cell = Cell::at(metrics, row, col);
    let shape = ui.cursor_shape();
    let rect = cursor_rect(shape, &cell, wide(ui, (row, col)));
    let mut instances = vec![Instance::solid(rect, cursor_bg)];
    if shape == CursorShape::Block {
        instances.extend(text(ui, metrics, glyphs, (row, col), cursor_fg));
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
        CursorShape::Vertical(n) => [x, y, percent(cell.x1 - cell.x0, n), height],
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

    pub fn image(rect: [f32; 4], glyph: &Glyph, color: u32) -> Instance {
        Instance {
            rect,
            atlas: glyph.atlas,
            color: rgba(color),
            kind: if glyph.color { Kind::Color } else { Kind::Mask },
            _pad: [0; 3],
        }
    }
}

/// A cell's pixel edges.
pub struct Cell {
    x0: f32,
    x1: f32,
    /// The right edge of the next cell, where a wide cell ends.
    x2: f32,
    y0: f32,
    y1: f32,
}

impl Cell {
    pub fn at(metrics: &Metrics, row: u16, col: u16) -> Cell {
        let edge = |i: u16, size: f64| (metrics.padding + (f64::from(i) * size).round()) as f32;
        let (width, height) = metrics.cell;
        Cell {
            x0: edge(col, width),
            x1: edge(col + 1, width),
            x2: edge(col + 2, width),
            y0: edge(row, height),
            y1: edge(row + 1, height),
        }
    }

    pub fn rect(&self, wide: bool) -> [f32; 4] {
        let x1 = if wide { self.x2 } else { self.x1 };
        [self.x0, self.y0, x1 - self.x0, self.y1 - self.y0]
    }
}

/// Whether the cell is the left half of a wide character (R4.2).
fn wide(ui: &Ui, (row, col): (u16, u16)) -> bool {
    col + 1 < ui.size().0 && ui.cell(row, col + 1).is_empty()
}

/// The cell's text, centered on the one or two cells it spans (spec.md 「セルの位置」). A space
/// draws nothing and never reaches the atlas (spec.md 「描画」).
fn text(
    ui: &Ui,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    (row, col): (u16, u16),
    color: u32,
) -> Option<Instance> {
    let text = ui.cell(row, col);
    if text.is_empty() || text == " " {
        return None;
    }
    let hl = ui.hl(row, col);
    let glyph = glyphs.glyph(text, hl.bold, hl.italic)?;
    let cell = Cell::at(metrics, row, col);
    Some(place(&glyph, metrics, &cell, wide(ui, (row, col)), color))
}

/// The glyph with its advance centered on the one or two cells it spans.
pub fn place(glyph: &Glyph, metrics: &Metrics, cell: &Cell, wide: bool, color: u32) -> Instance {
    let span = cell.rect(wide)[2];
    let pen = cell.x0 + ((f64::from(span) - glyph.advance) / 2.0).round() as f32;
    let x = pen + glyph.offset.0 as f32;
    let y = cell.y0 + (metrics.baseline + glyph.offset.1) as f32;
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
    use neovim_gui_core::rpc::{Message, Value};

    use super::*;

    const METRICS: Metrics = Metrics {
        cell: (10.0, 20.0),
        padding: 0.0,
        baseline: 15,
        underline: 17,
        strikethrough: 11,
        thickness: 1,
    };

    /// Hands out a 6x14 image per text. The advance comes from the table, or 10 (one cell).
    struct FakeGlyphs {
        advances: Vec<(&'static str, f64)>,
    }

    impl Glyphs for FakeGlyphs {
        fn glyph(&mut self, text: &str, _bold: bool, _italic: bool) -> Option<Glyph> {
            if text == " " {
                return None;
            }
            let advance = self
                .advances
                .iter()
                .find(|(t, _)| *t == text)
                .map_or(10.0, |(_, advance)| *advance);
            Some(Glyph {
                atlas: [100.0, 200.0, 6.0, 14.0],
                offset: (2, -12),
                advance,
                color: text == "😀",
            })
        }

        fn undercurl(&mut self) -> Option<Glyph> {
            Some(Glyph {
                atlas: [300.0, 0.0, 10.0, 4.0],
                offset: (0, 16),
                advance: 10.0,
                color: false,
            })
        }
    }

    fn glyphs() -> FakeGlyphs {
        FakeGlyphs {
            advances: vec![("あ", 16.0), ("😀", 22.0)],
        }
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
        let shown = build(ui, &METRICS, &mut glyphs());
        ui.handle(&redraw(vec![
            ("busy_start", vec![vec![]]),
            ("flush", vec![vec![]]),
        ]));
        let hidden = build(ui, &METRICS, &mut glyphs());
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
        let frame = build(&ui, &METRICS, &mut glyphs());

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
        let frame = build(&ui, &METRICS, &mut glyphs());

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
                (Kind::Mask, [10.0, 16.0, 10.0, 4.0], rgba(0x0000ff)),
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
        let frame = build(&ui, &METRICS, &mut glyphs());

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
    fn a_wide_cell_centers_its_glyph_on_two_cells() {
        let ui = ui(
            DEFAULTS,
            vec![],
            vec![cell("あ", 0), cell("", 0), cell("😀", 0), cell("", 0)],
        );
        let frame = build(&ui, &METRICS, &mut glyphs());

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
    fn cell_edges_round_to_whole_pixels_after_the_padding() {
        let metrics = Metrics {
            cell: (7.5, 15.5),
            padding: 12.0,
            ..METRICS
        };
        let ui = ui(
            DEFAULTS,
            vec![(1, map(&[("background", int(0x00ff00))]))],
            vec![cell(" ", 1), cell(" ", 1), cell(" ", 1), cell(" ", 1)],
        );
        let frame = build(&ui, &metrics, &mut glyphs());

        let rects: Vec<_> = frame.iter().map(|i| i.rect).collect();
        assert_eq!(
            rects,
            [
                [12.0, 12.0, 8.0, 16.0],
                [20.0, 12.0, 7.0, 16.0],
                [27.0, 12.0, 8.0, 16.0],
                [35.0, 12.0, 7.0, 16.0],
            ]
        );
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
    fn the_cursor_is_a_block_in_the_cell_colors_when_nvim_leaves_the_style_to_the_gui() {
        let hls = vec![
            (1, map(&[("foreground", int(0xff0000))])),
            (5, map(&[("background", int(0x00ffff))])),
        ];
        let mut ui = ui(DEFAULTS, hls, vec![cell("a", 1), cell("b", 1)]);
        for mode_idx in [1, 3] {
            cursor_at(&mut ui, (0, 1), mode_idx);
            ui.handle(&redraw(vec![
                ("mode_info_set", vec![vec![Value::Bool(false), modes()]]),
                ("flush", vec![vec![]]),
            ]));
            assert_eq!(
                cursor_of(&mut ui),
                [
                    (Kind::Solid, [10.0, 0.0, 10.0, 20.0], rgba(0xff0000)),
                    (Kind::Mask, [12.0, 3.0, 6.0, 14.0], rgba(0x202020)),
                ],
                "mode_idx {mode_idx}"
            );
        }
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
        let hidden = build(&ui, &METRICS, &mut glyphs());
        cursor_at(&mut ui, (0, 0), 0);
        assert_eq!(build(&ui, &METRICS, &mut glyphs()).len(), hidden.len() + 2);
        // The cursor can sit past the grid between a grid_resize and the next grid_cursor_goto.
        cursor_at(&mut ui, (5, 9), 0);
        assert_eq!(build(&ui, &METRICS, &mut glyphs()), hidden);
    }
}
