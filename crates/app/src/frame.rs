//! Turns the grid into the instances of one frame (spec.md 「描画」). Nothing here touches Metal, so
//! the tests below check a frame without a GPU.

use std::ops::Range;

use neovim_gui_core::image;
use neovim_gui_core::scale::{Layout, Role, Run};
use neovim_gui_core::ui::{CursorShape, HlAttr, Scale, Ui};

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Solid = 0,
    /// An atlas image whose alpha is tinted with the instance color.
    Mask = 1,
    /// An atlas image drawn with its own colors, such as an emoji.
    Color = 2,
    /// A piece of a loaded image, drawn from the image's texture (spec.md 「描き方」).
    Image = 3,
}

/// One quad. The layout matches `Instance` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    /// x, y, width, and height in pixels, from the top left of the drawable.
    pub rect: [f32; 4],
    /// x, y, width, and height in atlas pixels, or for Image in the texture, whose width and
    /// height are 1. Solid ignores it.
    pub atlas: [f32; 4],
    /// RGBA in 0..=1, with RGB premultiplied by alpha. Alpha is 1 except for the shades ░, ▒, and
    /// ▓ (spec.md 「ブロック要素」). Image ignores it.
    pub color: [f32; 4],
    pub kind: Kind,
    /// For Image, the id of the image whose texture it draws from. 0 for the other kinds.
    pub image: u32,
    _pad: [u32; 2],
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
    /// The font's image of one cell's text at `percent` of the font size, or None when it draws
    /// nothing, such as a space.
    fn glyph(&mut self, text: &str, bold: bool, italic: bool, percent: u16) -> Option<Glyph>;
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

/// Where text puts its baseline and the top edges of its lines, in pixels from the top of the rows
/// it draws over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lines {
    pub baseline: i32,
    pub underline: i32,
    pub strikethrough: i32,
    pub overline: i32,
    pub thickness: i32,
}

/// How one glyph draws: its face, its scale, and its baseline from the top of its span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    /// The scale times 100.
    pub percent: u16,
    pub baseline: i32,
}

impl Style {
    /// Regular at the font's own size, as the preedit draws (spec.md 「preedit」).
    pub fn regular(metrics: &Metrics) -> Style {
        Style {
            bold: false,
            italic: false,
            percent: 100,
            baseline: metrics.baseline,
        }
    }
}

impl Metrics {
    /// The side of the square that holds an arc's curve: half the smaller of the cell's width and
    /// height, rounded down (spec.md 「罫線」).
    pub fn arc_size(&self) -> usize {
        (self.cell.0.min(self.cell.1) / 2) as usize
    }

    /// The lines of a cell drawn at its own size.
    pub fn lines(&self) -> Lines {
        Lines {
            baseline: self.baseline,
            underline: self.underline,
            strikethrough: self.strikethrough,
            overline: 0,
            thickness: self.thickness,
        }
    }

    /// The lines of a run at `percent`, from the top of its two rows: each 1x position y moves to
    /// round((2 − g) × cell_height + g × y), and the thickness scales by g (spec.md 「並びを描く」).
    pub fn run_lines(&self, percent: u16) -> Lines {
        let p = i64::from(percent);
        let height = i64::from(self.cell.1);
        let at = |y: i32| ((200 - p) * height + p * i64::from(y) + 50).div_euclid(100) as i32;
        Lines {
            baseline: at(self.baseline),
            underline: at(self.underline),
            strikethrough: at(self.strikethrough),
            overline: at(0),
            thickness: ((p * i64::from(self.thickness) + 50) / 100).max(1) as i32,
        }
    }

    /// The style of a grid cell with `hl`. A shrink marker makes the glyph smaller, with its
    /// baseline at round((1 − g) × cell_height / 2 + g × b) (spec.md 「小さく描く文字」).
    pub fn style(&self, hl: &HlAttr) -> Style {
        let (percent, baseline) = match hl.scale {
            Scale::Shrink(percent) => {
                let p = i64::from(percent);
                let height = i64::from(self.cell.1);
                let baseline = (100 - p) * height + 2 * p * i64::from(self.baseline);
                (percent, (baseline + 100).div_euclid(200) as i32)
            }
            _ => (100, self.baseline),
        };
        Style {
            bold: hl.bold,
            italic: hl.italic,
            percent,
            baseline,
        }
    }
}

/// The instances of one part of the frame, kept apart until `build` puts them in drawing order.
#[derive(Default)]
struct Layers {
    backgrounds: Vec<Instance>,
    pieces: Vec<Instance>,
    texts: Vec<Instance>,
    lines: Vec<Instance>,
}

/// `pieces` grouped by image, so each image takes one draw (spec.md 「描画」).
fn by_image(mut pieces: Vec<Instance>) -> Vec<Instance> {
    pieces.sort_by_key(|piece| piece.image);
    pieces
}

/// The instances of one frame in drawing order, and where the cursor's are among them.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    instances: Vec<Instance>,
    cursor: Range<usize>,
}

impl Frame {
    /// The instances that reach the screen, in drawing order: the whole frame, or with a
    /// preedit's instances, the frame without its cursor and then the preedit. The preedit's
    /// cursor is then the only one (spec.md 「preedit」).
    pub fn shown<'a>(&'a self, preedit: Option<&'a [Instance]>) -> [&'a [Instance]; 3] {
        match preedit {
            None => [&self.instances, &[], &[]],
            Some(preedit) => [
                &self.instances[..self.cursor.start],
                &self.instances[self.cursor.end..],
                preedit,
            ],
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Draw {
    pub instances: Range<usize>,
    pub texture: Texture,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Texture {
    Atlas,
    Image(u32),
}

/// The draws of `instances` in order. Each run of one image's pieces is one draw, and so is each
/// run of other instances between them, so a frame with no image cells is one draw (spec.md
/// 「描画」).
pub fn draws<'a>(instances: impl IntoIterator<Item = &'a Instance>) -> Vec<Draw> {
    let mut draws: Vec<Draw> = Vec::new();
    for (i, instance) in instances.into_iter().enumerate() {
        let texture = match instance.kind {
            Kind::Image => Texture::Image(instance.image),
            _ => Texture::Atlas,
        };
        match draws.last_mut() {
            Some(draw) if draw.texture == texture => draw.instances.end = i + 1,
            _ => draws.push(Draw {
                instances: i..i + 1,
                texture,
            }),
        }
    }
    draws
}

/// Builds the frame in drawing order: backgrounds, image pieces, glyphs, lines, the cursor on a
/// run, the cells over the runs, then any other cursor (spec.md 「描画」, 「並びを描く」). `layout`
/// holds the runs of `ui`. `natural` gives the natural size in pixels of each image that the GUI
/// holds.
pub fn build(
    ui: &Ui,
    layout: &Layout,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    natural: impl Fn(u16) -> Option<(f64, f64)>,
) -> Frame {
    let (cols, rows) = ui.size();
    let mut plain = Layers::default();
    let mut over = Layers::default();
    for row in 0..rows {
        for col in 0..cols {
            let (opaque, out) = match layout.role(row, col) {
                Role::Plain => (false, &mut plain),
                Role::Over => (true, &mut over),
                Role::Run => continue,
            };
            cell(ui, metrics, glyphs, &natural, (row, col), opaque, out);
        }
    }
    let mut runs = Layers::default();
    for run in &layout.runs {
        draw_run(ui, metrics, glyphs, run, &mut runs);
    }
    let mut frame = plain.backgrounds;
    frame.extend(by_image(plain.pieces));
    frame.extend(runs.backgrounds);
    frame.extend(plain.texts);
    frame.extend(runs.texts);
    frame.extend(plain.lines);
    frame.extend(runs.lines);
    let cursor = cursor(ui, layout, metrics, glyphs);
    let over = [
        over.backgrounds,
        by_image(over.pieces),
        over.texts,
        over.lines,
    ];
    // The cursor on a run belongs to the run, so the cells over the run cover it too. A 1x cursor
    // can be inside one of those cells, so it goes last.
    let on_run = layout.cursor.is_some();
    if !on_run {
        frame.extend(over.iter().flatten());
    }
    let start = frame.len();
    frame.extend(cursor);
    let cursor = start..frame.len();
    if on_run {
        frame.extend(over.iter().flatten());
    }
    Frame {
        instances: frame,
        cursor,
    }
}

/// One cell at its own size, or smaller for a shrink marker (spec.md 「描画」, 「小さく描く文字」).
/// An `opaque` cell paints even the default background, so a cell over a run hides the run's
/// glyphs (spec.md 「拡大の並び」). An image cell draws its piece of the image instead of its text
/// and lines (spec.md 「描き方」).
fn cell(
    ui: &Ui,
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    natural: &impl Fn(u16) -> Option<(f64, f64)>,
    (row, col): (u16, u16),
    opaque: bool,
    out: &mut Layers,
) {
    let (fg, bg, _) = ui.default_colors();
    let cell = Cell::at(metrics, row, col);
    let hl = ui.hl(row, col);
    let colors = Colors::of(hl, (fg, bg));
    if opaque || colors.bg != bg {
        out.backgrounds
            .push(Instance::solid(cell.rect(false), colors.bg));
    }
    if hl.image {
        out.pieces
            .extend(piece(metrics, &cell, ui.cell(row, col), natural));
        return;
    }
    if !hl.conceal {
        text(
            metrics,
            glyphs,
            ui.cell(row, col),
            metrics.style(hl),
            cell.rect(wide(ui, (row, col))),
            colors.fg,
            &mut out.texts,
        );
    }
    let span = [cell.x, cell.y, cell.width];
    let wave = || glyphs.undercurl();
    lines(hl, colors, &metrics.lines(), span, wave, &mut out.lines);
}

/// The piece of its image that the image cell at `cell` with `text` draws, or None when the cell
/// draws its background only: for text that names no piece, an image that the GUI does not hold,
/// and a cell wholly outside the drawn image. The image's left edge is the placement's, and it is
/// drawn C cells wide at most, and never wider than `natural`, its natural size in pixels
/// (spec.md 「描き方」).
fn piece(
    metrics: &Metrics,
    cell: &Cell,
    text: &str,
    natural: &impl Fn(u16) -> Option<(f64, f64)>,
) -> Option<Instance> {
    let piece = image::piece(text)?;
    let (width, height) = natural(piece.id)?;
    let (cw, ch) = (f64::from(metrics.cell.0), f64::from(metrics.cell.1));
    let drawn = (f64::from(piece.cols) * cw).min(width);
    let tall = drawn * height / width;
    let (left, top) = (f64::from(piece.col) * cw, f64::from(piece.row) * ch);
    let (right, bottom) = ((left + cw).min(drawn), (top + ch).min(tall));
    if right <= left || bottom <= top {
        return None;
    }
    let (w, h) = (right - left, bottom - top);
    Some(Instance {
        rect: [cell.x, cell.y, w as f32, h as f32],
        atlas: [left / drawn, top / tall, w / drawn, h / tall].map(|n| n as f32),
        color: [1.0; 4],
        kind: Kind::Image,
        image: u32::from(piece.id),
        _pad: [0; 2],
    })
}

/// The underline, undercurl, strikethrough, and overline of `hl` across the span `[x, y, width]`,
/// with `at` measured from `y` (spec.md 「書体と装飾」, 「並びを描く」). `wave` gets the undercurl's
/// image.
fn lines(
    hl: &HlAttr,
    colors: Colors,
    at: &Lines,
    [x, y, width]: [f32; 3],
    wave: impl FnOnce() -> Option<Glyph>,
    out: &mut Vec<Instance>,
) {
    let line =
        |top: i32, color| Instance::solid([x, y + top as f32, width, at.thickness as f32], color);
    if hl.underline {
        out.push(line(at.underline, colors.special));
    }
    if hl.undercurl
        && let Some(wave) = wave()
    {
        out.push(place(
            &wave,
            at.baseline,
            [x, y, width, 0.0],
            colors.special,
        ));
    }
    if hl.strikethrough {
        out.push(line(at.strikethrough, colors.fg));
    }
    if hl.overline {
        out.push(line(at.overline, colors.fg));
    }
}

/// Where a run's two rows lie, in pixels (spec.md 「拡大の並び」).
struct RunRows {
    /// The run's left edge.
    x: f32,
    /// The top of the reserved row. A run without one draws from there too, then cuts.
    top: f32,
    height: f32,
    /// The top and bottom of the run's own row, where a run without a reserved row cuts.
    cut: Option<(f32, f32)>,
}

impl RunRows {
    fn of(run: &Run, metrics: &Metrics) -> RunRows {
        let cell = Cell::at(metrics, run.row, run.col);
        RunRows {
            x: cell.x,
            top: cell.y - cell.height,
            height: 2.0 * cell.height,
            cut: (!run.reserved).then_some((cell.y, cell.y + cell.height)),
        }
    }

    /// The rect from `left` to `right` pixels after the run's left edge, over both rows.
    fn span(&self, left: u32, right: u32) -> [f32; 4] {
        let width = right.saturating_sub(left) as f32;
        [self.x + left as f32, self.top, width, self.height]
    }

    /// Cuts `instances` to the run's own row when it has no reserved row, and an image's atlas
    /// rect with it (spec.md 「並びを描く」).
    fn clip(&self, instances: &mut Vec<Instance>) {
        let Some((y0, y1)) = self.cut else {
            return;
        };
        instances.retain_mut(|instance| {
            let [x, y, width, height] = instance.rect;
            let (top, bottom) = (y.max(y0), (y + height).min(y1));
            if bottom <= top {
                return false;
            }
            if instance.kind != Kind::Solid {
                instance.atlas[1] += top - y;
                instance.atlas[3] = bottom - top;
            }
            instance.rect = [x, top, width, bottom - top];
            true
        });
    }
}

/// A run's backgrounds, glyphs, and lines over its two rows (spec.md 「並びを描く」).
fn draw_run(ui: &Ui, metrics: &Metrics, glyphs: &mut impl Glyphs, run: &Run, out: &mut Layers) {
    let (fg, bg, _) = ui.default_colors();
    let rows = RunRows::of(run, metrics);
    let at = metrics.run_lines(run.percent);
    let mut layers = Layers::default();
    for c in &run.chars {
        let hl = ui.hl(run.row, c.col);
        let colors = Colors::of(hl, (fg, bg));
        let span = rows.span(c.left, c.right);
        if colors.bg != bg {
            layers.backgrounds.push(Instance::solid(span, colors.bg));
        }
        let style = Style {
            bold: hl.bold,
            italic: hl.italic,
            percent: run.percent,
            baseline: at.baseline,
        };
        if !hl.conceal
            && let Some(glyph) = glyph(glyphs, ui.cell(run.row, c.col), style, span, colors.fg)
        {
            layers.texts.push(glyph);
        }
        let wave = || {
            glyphs.drawn(Drawn::Wave {
                width: c.right - c.left,
                periods: c.width,
                percent: run.percent,
            })
        };
        let [x, y, width, _] = span;
        lines(hl, colors, &at, [x, y, width], wave, &mut layers.lines);
    }
    // From the last char's span to the run's last cell, the last char's background goes on.
    if let Some(last) = run.chars.last() {
        let colors = Colors::of(ui.hl(run.row, last.col), (fg, bg));
        let [x, y, _, height] = rows.span(last.right, last.right);
        let end = Cell::at(metrics, run.row, run.end).x;
        if end > x && colors.bg != bg {
            let fill = Instance::solid([x, y, end - x, height], colors.bg);
            layers.backgrounds.push(fill);
        }
    }
    rows.clip(&mut layers.backgrounds);
    rows.clip(&mut layers.texts);
    rows.clip(&mut layers.lines);
    out.backgrounds.extend(layers.backgrounds);
    out.texts.extend(layers.texts);
    out.lines.extend(layers.lines);
}

/// The cursor's rect, and for Block the glyph under it in the cursor's foreground (spec.md
/// 「カーソル」, 「並びの上のカーソル」).
fn cursor(ui: &Ui, layout: &Layout, metrics: &Metrics, glyphs: &mut impl Glyphs) -> Vec<Instance> {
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
    let shape = ui.cursor_shape();
    let cell_size = (metrics.cell.0 as f32, metrics.cell.1 as f32);
    let redraws_text = shape == CursorShape::Block && !hl.conceal && !hl.image;
    if let Some(span) = layout.cursor {
        let run = &layout.runs[span.run];
        let rows = RunRows::of(run, metrics);
        let rect = rows.span(span.left, span.right);
        let mut instances = vec![Instance::solid(
            cursor_rect(shape, rect, cell_size),
            cursor_bg,
        )];
        if redraws_text && span.char.is_some() {
            let style = Style {
                bold: hl.bold,
                italic: hl.italic,
                percent: run.percent,
                baseline: metrics.run_lines(run.percent).baseline,
            };
            instances.extend(glyph(glyphs, ui.cell(row, col), style, rect, cursor_fg));
        }
        rows.clip(&mut instances);
        return instances;
    }
    let span = Cell::at(metrics, row, col).rect(wide(ui, (row, col)));
    let mut instances = vec![Instance::solid(
        cursor_rect(shape, span, cell_size),
        cursor_bg,
    )];
    if redraws_text {
        let style = metrics.style(hl);
        text(
            metrics,
            glyphs,
            ui.cell(row, col),
            style,
            span,
            cursor_fg,
            &mut instances,
        );
    }
    instances
}

/// The part of `span` that a cursor of `shape` covers. Horizontal and Vertical take their share
/// of one cell's height and width, `cell` (spec.md 「カーソル」, 「並びの上のカーソル」).
pub fn cursor_rect(
    shape: CursorShape,
    [x, y, width, height]: [f32; 4],
    (cell_width, cell_height): (f32, f32),
) -> [f32; 4] {
    let percent = |length: f32, n: u8| (length * f32::from(n) / 100.0).round().max(1.0);
    match shape {
        CursorShape::Block => [x, y, width, height],
        CursorShape::Horizontal(n) => {
            let h = percent(cell_height, n);
            [x, y + height - h, width, h]
        }
        CursorShape::Vertical(n) => [x, y, percent(cell_width, n), height],
    }
}

impl Instance {
    pub fn solid(rect: [f32; 4], color: u32) -> Instance {
        Instance {
            rect,
            atlas: [0.0; 4],
            color: rgba(color),
            kind: Kind::Solid,
            image: 0,
            _pad: [0; 2],
        }
    }

    fn image(rect: [f32; 4], glyph: &Glyph, color: u32) -> Instance {
        Instance {
            rect,
            atlas: glyph.atlas,
            color: rgba(color),
            kind: if glyph.color { Kind::Color } else { Kind::Mask },
            image: 0,
            _pad: [0; 2],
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
/// 「ブロック要素」), and a box drawing character as lines over `span` (spec.md 「罫線」). Only the
/// font's glyphs take the size of `style`.
pub fn text(
    metrics: &Metrics,
    glyphs: &mut impl Glyphs,
    text: &str,
    style: Style,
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
    } else {
        out.extend(glyph(glyphs, text, style, span, color));
    }
}

/// The font's glyph of `text` in `style`, with its advance centered on `span`, or None for a space
/// and for a text with no image (spec.md 「セルの位置」, 「並びを描く」). Block elements and box
/// drawing characters draw as the font's glyphs here too.
pub fn glyph(
    glyphs: &mut impl Glyphs,
    text: &str,
    style: Style,
    span: [f32; 4],
    color: u32,
) -> Option<Instance> {
    if text.is_empty() || text == " " {
        return None;
    }
    let glyph = glyphs.glyph(text, style.bold, style.italic, style.percent)?;
    Some(place(&glyph, style.baseline, span, color))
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
    Curve {
        corner: Corner,
        width: u32,
    },
    Diagonal {
        lines: Diagonal,
        width: u32,
    },
    /// A run char's undercurl: `periods` periods across its span `width` pixels wide, at the
    /// run's scale (spec.md 「並びを描く」).
    Wave {
        width: u32,
        periods: u16,
        percent: u16,
    },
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
                out.push(place(&curve, metrics.baseline, span, color));
            }
        }
        BoxDrawing::Diagonal(diagonal) => {
            let shape = Drawn::Diagonal {
                lines: diagonal,
                width: width as u32,
            };
            if let Some(line) = glyphs.drawn(shape) {
                out.push(place(&line, metrics.baseline, span, color));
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

/// The glyph with its advance centered on `span`, on the baseline `baseline` pixels below the
/// span's top (spec.md 「セルの位置」).
fn place(glyph: &Glyph, baseline: i32, [x, y, width, _]: [f32; 4], color: u32) -> Instance {
    let pen = x + ((f64::from(width) - glyph.advance) / 2.0).round() as f32;
    let x = pen + glyph.offset.0 as f32;
    let y = y + (baseline + glyph.offset.1) as f32;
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

    use neovim_gui_core::rpc::{self, Decoder, Value};
    use neovim_gui_core::scale;

    use unicode_width::UnicodeWidthChar;

    use super::*;
    use crate::font::{self, Bitmap};
    use crate::preedit::{self, Anchor, Preedit};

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
    /// frame that asks for one shows it. The advance is 10 (one cell), but 9.5 for i, 11 for W,
    /// 16 for あ, and 22 for 😀, times the percent. The atlas x is 100 at the font's own size and 1000 plus the percent
    /// at any other. The undercurl and the images that the GUI draws are the real ones for
    /// `metrics`, at a made-up place in the atlas.
    struct FakeGlyphs {
        metrics: Metrics,
        drawn_images: bool,
        /// The shapes the frame asked for, in order.
        requested: Vec<Drawn>,
    }

    impl Glyphs for FakeGlyphs {
        fn glyph(&mut self, text: &str, bold: bool, italic: bool, percent: u16) -> Option<Glyph> {
            let advance = match text {
                "i" => 9.5,
                "W" => 11.0,
                "あ" => 16.0,
                "😀" => 22.0,
                _ => 10.0,
            } * f64::from(percent)
                / 100.0;
            let style = u8::from(bold) + 2 * u8::from(italic);
            let x = match percent {
                100 => 100.0,
                _ => 1000.0 + f32::from(percent),
            };
            Some(Glyph {
                atlas: [x, 200.0 + 100.0 * f32::from(style), 6.0, 14.0],
                offset: (2, -12),
                advance,
                color: text == "😀",
            })
        }

        fn drawn(&mut self, shape: Drawn) -> Option<Glyph> {
            self.requested.push(shape);
            self.drawn_images.then(|| drawn_image(&self.metrics, shape))
        }

        fn undercurl(&mut self) -> Option<Glyph> {
            font::undercurl(&self.metrics).map(|wave| image(wave, [300.0, 0.0]))
        }
    }

    fn glyphs(metrics: Metrics) -> FakeGlyphs {
        FakeGlyphs {
            metrics,
            drawn_images: true,
            requested: Vec::new(),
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
            Drawn::Wave {
                width,
                periods,
                percent,
            } => (7, width, font::run_wave(width, periods, percent, metrics)),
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

    /// The frame of `ui` with its runs.
    fn frame_of(ui: &Ui, metrics: &Metrics, glyphs: &mut impl Glyphs) -> Vec<Instance> {
        build(
            ui,
            &scale::layout(ui, metrics.cell.0),
            metrics,
            glyphs,
            |_| None,
        )
        .instances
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

    /// Hands `ui` one redraw notification: each event is a name and its argument lists.
    fn redraw(ui: &mut Ui, events: Vec<(&str, Vec<Vec<Value>>)>) {
        let batch = |(name, calls): (&str, Vec<Vec<Value>>)| {
            Value::Array(
                std::iter::once(str(name))
                    .chain(calls.into_iter().map(Value::Array))
                    .collect(),
            )
        };
        let params = events.into_iter().map(batch).collect();
        let msg = Value::Array(vec![int(2), str("redraw"), Value::Array(params)]);
        let mut decoder = Decoder::new();
        decoder.push(&rpc::encode_value(&msg));
        for msg in decoder.messages() {
            ui.handle(&msg);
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
        redraw(
            &mut ui,
            vec![
                ("grid_resize", vec![vec![int(1), int(4), int(2)]]),
                ("default_colors_set", vec![colors]),
                ("hl_attr_define", hls),
                ("grid_line", vec![line]),
                ("busy_start", vec![vec![]]),
                ("flush", vec![vec![]]),
            ],
        );
        ui
    }

    /// Shows the cursor at (row, col) in the mode_info entry `mode_idx`, as nvim's defaults do:
    /// 0 is block, 1 is vertical 25, and 2 is horizontal 20. Entry 3 is a block with attr_id 5.
    /// Entries 4 and 5 are vertical 1 and horizontal 1.
    fn cursor_at(ui: &mut Ui, (row, col): (i64, i64), mode_idx: i64) {
        redraw(
            ui,
            vec![
                ("mode_info_set", vec![vec![Value::Bool(true), modes()]]),
                ("mode_change", vec![vec![str("any"), int(mode_idx)]]),
                ("grid_cursor_goto", vec![vec![int(1), int(row), int(col)]]),
                ("busy_stop", vec![vec![]]),
                ("flush", vec![vec![]]),
            ],
        );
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
            entry("vertical", 1, 0),
            entry("horizontal", 1, 0),
        ])
    }

    /// What the cursor adds to the frame: the frame minus the same frame under busy_start.
    fn cursor_of(ui: &mut Ui) -> Vec<(Kind, [f32; 4], [f32; 4])> {
        let shown = frame_of(ui, &METRICS, &mut glyphs(METRICS));
        redraw(
            ui,
            vec![("busy_start", vec![vec![]]), ("flush", vec![vec![]])],
        );
        let hidden = frame_of(ui, &METRICS, &mut glyphs(METRICS));
        redraw(
            ui,
            vec![("busy_stop", vec![vec![]]), ("flush", vec![vec![]])],
        );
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
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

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
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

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
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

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
            let frame = frame_of(ui, &METRICS, &mut glyphs(METRICS));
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
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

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
        let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));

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
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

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
    fn a_glyph_offset_rounds_half_away_from_zero() {
        let ui = ui(DEFAULTS, vec![], vec![cell("i", 0), cell("W", 0)]);
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));

        let glyphs: Vec<_> = frame.iter().map(|i| (i.kind, i.rect)).collect();
        assert_eq!(
            glyphs,
            [
                // i advances 9.5 in a 10-pixel cell: the pen moves round(0.25) = 0.
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0]),
                // W advances 11: the pen moves round(-0.5) = -1.
                (Kind::Mask, [11.0, 3.0, 6.0, 14.0]),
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
        let rects: Vec<_> = frame_of(&ui, &metrics, &mut glyphs(metrics))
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
    fn vertical_and_horizontal_are_at_least_one_pixel() {
        // 1 % of the 10-pixel width and of the 20-pixel height both round to 0.
        let mut ui = ui(DEFAULTS, vec![], vec![cell(" ", 0)]);
        let color = rgba(DEFAULTS.0);
        cursor_at(&mut ui, (0, 0), 4);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 0.0, 1.0, 20.0], color)]
        );
        cursor_at(&mut ui, (0, 0), 5);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 19.0, 10.0, 1.0], color)]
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
        let hidden = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        cursor_at(&mut ui, (0, 0), 0);
        assert_eq!(
            frame_of(&ui, &METRICS, &mut glyphs(METRICS)).len(),
            hidden.len() + 2
        );
        // The cursor can sit past the grid between a grid_resize and the next grid_cursor_goto.
        cursor_at(&mut ui, (5, 9), 0);
        assert_eq!(frame_of(&ui, &METRICS, &mut glyphs(METRICS)), hidden);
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
        let cells = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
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
            kinds_rects_colors(&frame_of(&ui, &metrics, &mut glyphs(metrics))),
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
        redraw(
            &mut ui,
            vec![("grid_line", vec![line]), ("flush", vec![vec![]])],
        );
        let rects: Vec<_> = frame_of(&ui, &metrics, &mut glyphs(metrics))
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
            kinds_rects_colors(&frame_of(&ui, &METRICS, &mut glyphs(METRICS))),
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
        let drawn: Vec<_> = frame_of(&ui, &METRICS, &mut glyphs(METRICS))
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
        redraw(
            &mut ui,
            vec![
                ("grid_resize", vec![size]),
                ("grid_line", lines),
                ("flush", vec![vec![]]),
            ],
        );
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
            let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));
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
                    let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));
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
                solid_pixels(&frame_of(&ui, &metrics, &mut glyphs(metrics)), DEFAULTS.0),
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
            solid_pixels(&frame_of(&ui, &metrics, &mut glyphs(metrics)), DEFAULTS.0),
            want
        );
    }

    #[test]
    fn a_wide_box_drawing_character_centers_its_lines_on_both_cells() {
        let ui = ui(DEFAULTS, vec![], vec![cell("┼", 0), cell("", 0)]);
        let mut want = pixels(0..20, 10..11);
        want.extend(pixels(10..11, 0..20));
        assert_eq!(
            solid_pixels(&frame_of(&ui, &METRICS, &mut glyphs(METRICS)), DEFAULTS.0),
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
        let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));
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
        let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));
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
        let frame = frame_of(&ui, &METRICS, &mut no_drawn_images());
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
            let frame = frame_of(&ui, &metrics, &mut glyphs(metrics));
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
            masks(&frame_of(&ui, &metrics, &mut glyphs(metrics))),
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
            masks(&frame_of(&ui, &METRICS, &mut glyphs(METRICS))),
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
        let drawn: Vec<_> = frame_of(&ui, &METRICS, &mut glyphs(METRICS))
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
        assert_eq!(frame_of(&ui, &METRICS, &mut no_drawn_images()), []);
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
        let drawn: Vec<_> = frame_of(&ui, &METRICS, &mut glyphs(METRICS))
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

    // ---------------------------------------------------------------- runs and shrunk cells

    const RED: u32 = 0xff0000;
    const BLUE: u32 = 0x0000fe;
    const GREEN: u32 = 0x00fe00;

    fn flag(name: &str) -> (&str, Value) {
        (name, Value::Bool(true))
    }

    fn color(name: &str, rgb: u32) -> (&str, Value) {
        (name, int(rgb.into()))
    }

    fn pad() -> (char, &'static str, Value) {
        ('p', "NeovimGuiScalePad", map(&[flag("bold")]))
    }

    /// A grid of `rows` whose cells take the hl of their letter in `marks`. '.' is hl 0, and each
    /// other letter is the hl that `hls` gives it, with the group's name in its info. A wide
    /// character takes two cells. The cursor stays hidden until `cursor_at`.
    fn marked(rows: &[&str], marks: &[&str], hls: &[(char, &str, Value)]) -> Ui {
        let rows: Vec<Vec<String>> = rows
            .iter()
            .map(|text| {
                text.chars()
                    .flat_map(|c| match c.width() {
                        Some(2) => vec![c.to_string(), String::new()],
                        _ => vec![c.to_string()],
                    })
                    .collect()
            })
            .collect();
        marked_cells(&rows, marks, hls)
    }

    fn marked_cells(rows: &[Vec<String>], marks: &[&str], hls: &[(char, &str, Value)]) -> Ui {
        let id = |letter: char| match letter {
            '.' => 0,
            _ => 1 + hls.iter().position(|(l, _, _)| *l == letter).unwrap() as i64,
        };
        let defines = hls
            .iter()
            .map(|(letter, group, attr)| {
                let info = map(&[("kind", str("syntax")), ("hi_name", str(group))]);
                vec![
                    int(id(*letter)),
                    attr.clone(),
                    map(&[]),
                    Value::Array(vec![info]),
                ]
            })
            .collect();
        let lines = rows
            .iter()
            .zip(marks)
            .enumerate()
            .map(|(row, (texts, marks))| {
                let cells = texts.iter().zip(marks.chars()).map(|(t, m)| cell(t, id(m)));
                let cells = Value::Array(cells.collect());
                vec![int(1), int(row as i64), int(0), cells, Value::Bool(false)]
            })
            .collect();
        let (fg, bg, sp) = DEFAULTS;
        let colors = [fg, bg, sp].map(|c| int(c.into()));
        let size = vec![int(1), int(marks[0].len() as i64), int(rows.len() as i64)];
        let mut ui = Ui::new();
        redraw(
            &mut ui,
            vec![
                ("grid_resize", vec![size]),
                (
                    "default_colors_set",
                    vec![[&colors[..], &[int(-1), int(-1)]].concat()],
                ),
                ("hl_attr_define", defines),
                ("grid_line", lines),
                ("busy_start", vec![vec![]]),
                ("flush", vec![vec![]]),
            ],
        );
        ui
    }

    /// A 2x run "A B" on row 1 under a reserved row 0, with a pad at column 4 after B's own.
    fn heading_2x() -> Ui {
        let heading = map(&[
            flag("bold"),
            color("foreground", RED),
            color("background", BLUE),
        ]);
        marked(
            &["        ", "A B     "],
            &["pppppppp", "apapp..."],
            &[('a', "NeovimGuiScale200", heading), pad()],
        )
    }

    #[test]
    fn a_run_paints_each_chars_span_over_both_rows_and_sets_its_glyph_on_the_bottom() {
        // At 2x, off(1) = 20 and off(2) = 40. The run's rows are 0 and 1, 40 pixels tall, and its
        // baseline is round(0 × 20 + 2 × 15) = 30 below their top.
        let frame = frame_of(&heading_2x(), &METRICS, &mut glyphs(METRICS));
        assert_eq!(
            kinds_rects_colors(&frame),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 40.0], rgba(BLUE)),
                (Kind::Solid, [20.0, 0.0, 20.0, 40.0], rgba(BLUE)),
                // The run's last cell, the pad at column 4, takes B's background.
                (Kind::Solid, [40.0, 0.0, 10.0, 40.0], rgba(BLUE)),
                // Glyphs at 200 percent advance 20, as wide as their spans.
                (Kind::Mask, [2.0, 18.0, 6.0, 14.0], rgba(RED)),
                (Kind::Mask, [22.0, 18.0, 6.0, 14.0], rgba(RED)),
            ]
        );
        let atlas: Vec<_> = of_kind(&frame, Kind::Mask)
            .iter()
            .map(|i| i.atlas)
            .collect();
        assert_eq!(
            atlas,
            [[1200.0, 300.0, 6.0, 14.0]; 2],
            "bold at 200 percent"
        );
    }

    #[test]
    fn a_run_at_one_and_a_half_rounds_its_spans_and_baseline_half_up() {
        // With 11-pixel cells, g × W × cell_width is 16.5 and 33, so the spans end at 17 and 33.
        // The baseline is round(0.5 × 20 + 1.5 × 15) = round(32.5) = 33 below the run's top.
        let metrics = Metrics {
            cell: (11, 20),
            ..METRICS
        };
        let heading = map(&[color("background", BLUE)]);
        let ui = marked(
            &["    ", "a b "],
            &["pppp", "apa."],
            &[('a', "NeovimGuiScale150", heading), pad()],
        );
        assert_eq!(
            kinds_rects_colors(&frame_of(&ui, &metrics, &mut glyphs(metrics))),
            [
                (Kind::Solid, [0.0, 0.0, 17.0, 40.0], rgba(BLUE)),
                (Kind::Solid, [17.0, 0.0, 16.0, 40.0], rgba(BLUE)),
                // The glyphs advance 15, so each pen moves right by half of what is left.
                (Kind::Mask, [3.0, 21.0, 6.0, 14.0], rgba(DEFAULTS.0)),
                (Kind::Mask, [20.0, 21.0, 6.0, 14.0], rgba(DEFAULTS.0)),
            ]
        );
    }

    #[test]
    fn a_concealed_run_char_keeps_lines_moved_and_thickened_by_the_scale() {
        // At 1.5, the 1x lines at 17, 11, and 0 move to round(0.5 × 20 + 1.5 × y): 36, 27, and 10.
        // Their thickness is round(1.5 × 1) = 2. The spans are 0 to 15 and 15 to 30.
        let heading = map(&[
            flag("conceal"),
            flag("underline"),
            flag("strikethrough"),
            flag("overline"),
            color("special", GREEN),
        ]);
        let ui = marked(
            &["    ", "a b "],
            &["pppp", "apa."],
            &[('a', "NeovimGuiScale150", heading), pad()],
        );
        let (fg, special) = (rgba(DEFAULTS.0), rgba(GREEN));
        assert_eq!(
            kinds_rects_colors(&frame_of(&ui, &METRICS, &mut glyphs(METRICS))),
            [
                (Kind::Solid, [0.0, 36.0, 15.0, 2.0], special),
                (Kind::Solid, [0.0, 27.0, 15.0, 2.0], fg),
                (Kind::Solid, [0.0, 10.0, 15.0, 2.0], fg),
                (Kind::Solid, [15.0, 36.0, 15.0, 2.0], special),
                (Kind::Solid, [15.0, 27.0, 15.0, 2.0], fg),
                (Kind::Solid, [15.0, 10.0, 15.0, 2.0], fg),
            ]
        );
    }

    #[test]
    fn a_run_chars_undercurl_takes_one_period_per_cell_of_its_width_on_the_scaled_underline() {
        // At 1.5, a spans 0 to 15 and あ spans 15 to off(3) = 1.5 × 3 × 10 = 45. Each wave is 8
        // pixels high, centered on the scaled underline at 36 + 2 / 2 = 37.
        let heading = map(&[flag("undercurl")]);
        let ui = marked(
            &["      ", "a あ  "],
            &["pppppp", "apaap."],
            &[('a', "NeovimGuiScale150", heading), pad()],
        );
        let mut glyphs = glyphs(METRICS);
        let frame = frame_of(&ui, &METRICS, &mut glyphs);
        assert_eq!(
            glyphs.requested,
            [
                Drawn::Wave {
                    width: 15,
                    periods: 1,
                    percent: 150
                },
                Drawn::Wave {
                    width: 30,
                    periods: 2,
                    percent: 150
                },
            ]
        );
        let waves: Vec<_> = frame
            .iter()
            .filter(|i| i.rect[1] > 30.0)
            .map(|i| i.rect)
            .collect();
        assert_eq!(waves, [[0.0, 33.0, 15.0, 8.0], [15.0, 33.0, 30.0, 8.0]]);
    }

    #[test]
    fn a_run_without_a_reserved_row_is_cut_to_its_own_row() {
        // On row 0 the run has no reserved row. It draws from 20 pixels above the grid, then cuts
        // at 0 and 20: the glyph at -2 loses its top 2 rows, and the overline at -20 goes.
        let heading = map(&[
            color("background", BLUE),
            flag("underline"),
            flag("overline"),
        ]);
        let ui = marked(
            &["A B ", "    "],
            &["apap", "...."],
            &[('a', "NeovimGuiScale200", heading), pad()],
        );
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let fg = rgba(DEFAULTS.0);
        assert_eq!(
            kinds_rects_colors(&frame),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 20.0], rgba(BLUE)),
                (Kind::Solid, [20.0, 0.0, 20.0, 20.0], rgba(BLUE)),
                (Kind::Mask, [2.0, 0.0, 6.0, 12.0], fg),
                (Kind::Mask, [22.0, 0.0, 6.0, 12.0], fg),
                // The underline at round(2 × 17) − 20 = 14 stays.
                (Kind::Solid, [0.0, 14.0, 20.0, 2.0], fg),
                (Kind::Solid, [20.0, 14.0, 20.0, 2.0], fg),
            ]
        );
        assert_eq!(
            of_kind(&frame, Kind::Mask)[0].atlas,
            [1200.0, 202.0, 6.0, 12.0]
        );
    }

    #[test]
    fn a_cell_over_the_reserved_row_draws_after_the_runs_glyphs() {
        // The menu cell m sits on the reserved row in the run's columns. Its background is the
        // default one, which a plain cell leaves unpainted.
        let menu = map(&[color("background", DEFAULTS.1)]);
        let ui = marked(
            &["m   ", "A B "],
            &["mppp", "apap"],
            &[
                ('a', "NeovimGuiScale200", map(&[flag("bold")])),
                pad(),
                ('m', "Pmenu", menu),
            ],
        );
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let fg = rgba(DEFAULTS.0);
        assert_eq!(
            kinds_rects_colors(&frame),
            [
                (Kind::Mask, [2.0, 18.0, 6.0, 14.0], fg),
                (Kind::Mask, [22.0, 18.0, 6.0, 14.0], fg),
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(DEFAULTS.1)),
                (Kind::Mask, [2.0, 3.0, 6.0, 14.0], fg),
            ]
        );
    }

    /// The color of the last solid rect over the pixel at `(x, y)`, the one on top.
    fn top_solid_at(frame: &[Instance], (x, y): (f32, f32)) -> Option<[f32; 4]> {
        frame
            .iter()
            .rev()
            .find(|i| {
                let [rx, ry, width, height] = i.rect;
                i.kind == Kind::Solid && rx <= x && x < rx + width && ry <= y && y < ry + height
            })
            .map(|i| i.color)
    }

    #[test]
    fn a_float_on_a_pad_draws_over_the_span_of_the_char_before_it() {
        // The float cell g covers A's pad, so A's run ends at column 1, but A's 2x span reaches
        // column 2. Above g, the reserved row's pad still shows A's upper half.
        let ui = marked(
            &["    ", "A B "],
            &["pppp", "agap"],
            &[
                ('a', "NeovimGuiScale200", map(&[color("background", RED)])),
                pad(),
                ('g', "Pmenu", map(&[color("background", GREEN)])),
            ],
        );
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        assert_eq!(top_solid_at(&frame, (15.0, 30.0)), Some(rgba(GREEN)));
        assert_eq!(top_solid_at(&frame, (15.0, 10.0)), Some(rgba(RED)));
    }

    #[test]
    fn a_block_element_and_a_box_drawing_character_in_a_run_draw_as_scaled_glyphs() {
        let ui = marked(
            &["    ", "█ ─ "],
            &["pppp", "apap"],
            &[('a', "NeovimGuiScale200", map(&[flag("italic")])), pad()],
        );
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let masks: Vec<_> = frame.iter().map(|i| (i.kind, i.rect, i.atlas)).collect();
        assert_eq!(
            masks,
            [
                (
                    Kind::Mask,
                    [2.0, 18.0, 6.0, 14.0],
                    [1200.0, 400.0, 6.0, 14.0]
                ),
                (
                    Kind::Mask,
                    [22.0, 18.0, 6.0, 14.0],
                    [1200.0, 400.0, 6.0, 14.0]
                ),
            ]
        );
    }

    #[test]
    fn the_cursor_on_a_run_takes_the_chars_span_over_both_rows() {
        let mut ui = heading_2x();
        // The block covers B's span in B's foreground and redraws B at 2x in its background.
        cursor_at(&mut ui, (1, 2), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [20.0, 0.0, 20.0, 40.0], rgba(RED)),
                (Kind::Mask, [22.0, 18.0, 6.0, 14.0], rgba(BLUE)),
            ]
        );
        // A bar is a quarter of a cell wide, round(2.5) = 3, and two rows tall.
        cursor_at(&mut ui, (1, 0), 1);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 0.0, 3.0, 40.0], rgba(RED))]
        );
        // Horizontal 20 takes round(20 × 0.2) = 4 rows of pixels at the run's bottom.
        cursor_at(&mut ui, (1, 0), 2);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [0.0, 36.0, 20.0, 4.0], rgba(RED))]
        );
        // Right after the run's last cell, the block is one cell wide from B's span's end, with no
        // glyph. The cell under it has the default colors.
        cursor_at(&mut ui, (1, 5), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [(Kind::Solid, [40.0, 0.0, 10.0, 40.0], rgba(DEFAULTS.0))]
        );
        // On a pad, the cursor is the pad cell's own, in the pad's default colors.
        cursor_at(&mut ui, (1, 1), 0);
        let on_pad = (Kind::Solid, [10.0, 20.0, 10.0, 20.0], rgba(DEFAULTS.0));
        assert_eq!(cursor_of(&mut ui), [on_pad]);
    }

    #[test]
    fn the_cursor_on_a_run_draws_under_a_float_that_cut_the_run_short() {
        // The float cell x covers A's pad, so the block on A's 2x span reaches under x. x stays
        // green, and the reserved row above x shows the block.
        let mut ui = marked(
            &["    ", "AxB "],
            &["pppp", "agap"],
            &[
                ('a', "NeovimGuiScale200", map(&[color("background", RED)])),
                pad(),
                ('g', "Pmenu", map(&[color("background", GREEN)])),
            ],
        );
        cursor_at(&mut ui, (1, 0), 0);
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let block = Some(rgba(DEFAULTS.0));
        assert_eq!(top_solid_at(&frame, (5.0, 30.0)), block);
        assert_eq!(top_solid_at(&frame, (15.0, 10.0)), block);
        assert_eq!(top_solid_at(&frame, (15.0, 30.0)), Some(rgba(GREEN)));
        // On x itself, the cursor is a 1x cursor in the float, so it stays on top.
        cursor_at(&mut ui, (1, 1), 0);
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        assert_eq!(top_solid_at(&frame, (15.0, 30.0)), block);
    }

    #[test]
    fn the_cursor_in_a_float_right_after_a_cut_short_run_keeps_its_cell() {
        // The float g covers A's pads, so A's run is cut short at column 1. The block on the
        // float's first cell, a space, is the float's own 1x cursor. It shows in that cell, and
        // not in column 2 or in the reserved row above column 2.
        let mut ui = marked(
            &["    ", "A   "],
            &["pppp", "aggg"],
            &[
                ('a', "NeovimGuiScale200", map(&[color("background", RED)])),
                pad(),
                ('g', "Pmenu", map(&[color("background", GREEN)])),
            ],
        );
        cursor_at(&mut ui, (1, 1), 0);
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let block = Some(rgba(DEFAULTS.0));
        assert_eq!(
            top_solid_at(&frame, (15.0, 30.0)),
            block,
            "the float's cell"
        );
        assert_eq!(top_solid_at(&frame, (25.0, 30.0)), Some(rgba(GREEN)));
        assert_eq!(top_solid_at(&frame, (25.0, 10.0)), None, "the reserved row");
    }

    #[test]
    fn the_block_cursor_on_a_char_right_after_a_run_keeps_its_cell_and_redraws_it() {
        // x is unmarked, right after A's run, so the cursor is x's own 1x cell.
        let mut ui = marked(
            &["    ", "A x "],
            &["pppp", "ap.."],
            &[('a', "NeovimGuiScale200", map(&[flag("bold")])), pad()],
        );
        cursor_at(&mut ui, (1, 2), 0);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [20.0, 20.0, 10.0, 20.0], rgba(DEFAULTS.0)),
                (Kind::Mask, [22.0, 23.0, 6.0, 14.0], rgba(DEFAULTS.1)),
            ]
        );
    }

    #[test]
    fn the_cursor_on_a_run_without_a_reserved_row_is_cut_too() {
        let ui = marked(
            &["A B ", "    "],
            &["apap", "...."],
            &[('a', "NeovimGuiScale200", map(&[flag("bold")])), pad()],
        );
        let mut ui = ui;
        cursor_at(&mut ui, (0, 0), 0);
        let fg = rgba(DEFAULTS.0);
        let bg = rgba(DEFAULTS.1);
        assert_eq!(
            cursor_of(&mut ui),
            [
                (Kind::Solid, [0.0, 0.0, 20.0, 20.0], fg),
                (Kind::Mask, [2.0, 0.0, 6.0, 12.0], bg),
            ]
        );
    }

    #[test]
    fn a_shrunk_cell_draws_a_smaller_glyph_in_its_middle_and_keeps_its_lines() {
        // At 0.85 the glyph advances 8.5, so its pen moves right by round(0.75) = 1, and its
        // baseline sits at round(0.15 × 20 / 2 + 0.85 × 15) = round(14.25) = 14. At 0.7 the pen
        // moves round(1.5) = 2, and the baseline round(13.5) = 14 rounds half up. The block
        // element and the underlines keep their own size.
        let small = map(&[flag("underline")]);
        let smaller = map(&[flag("bold")]);
        let mut ui = marked(
            &["ab█c"],
            &["ssst"],
            &[
                ('s', "NeovimGuiScale085", small),
                ('t', "NeovimGuiScale070", smaller),
            ],
        );
        let frame = frame_of(&ui, &METRICS, &mut glyphs(METRICS));
        let fg = rgba(DEFAULTS.0);
        assert_eq!(
            kinds_rects_colors(&frame),
            [
                (Kind::Mask, [3.0, 2.0, 6.0, 14.0], fg),
                (Kind::Mask, [13.0, 2.0, 6.0, 14.0], fg),
                (Kind::Solid, [20.0, 0.0, 10.0, 20.0], fg),
                (Kind::Mask, [34.0, 2.0, 6.0, 14.0], fg),
                (Kind::Solid, [0.0, 17.0, 10.0, 1.0], fg),
                (Kind::Solid, [10.0, 17.0, 10.0, 1.0], fg),
                (Kind::Solid, [20.0, 17.0, 10.0, 1.0], fg),
            ]
        );
        assert_eq!(of_kind(&frame, Kind::Mask)[0].atlas[0], 1085.0);
        // The block cursor keeps the cell's size and redraws the glyph small.
        cursor_at(&mut ui, (0, 0), 0);
        let cursor: Vec<_> = cursor_of(&mut ui)
            .iter()
            .map(|(kind, rect, _)| (*kind, *rect))
            .collect();
        assert_eq!(
            cursor,
            [
                (Kind::Solid, [0.0, 0.0, 10.0, 20.0]),
                (Kind::Mask, [3.0, 2.0, 6.0, 14.0]),
            ]
        );
    }

    // ---------------------------------------------------------------- the frame under a preedit

    /// What reaches the screen from the frame of `ui`, with the preedit `text` on top and its
    /// cursor at `cursor_utf16`, or from the frame alone for None.
    fn on_screen(ui: &Ui, preedit: Option<(&str, usize)>) -> Vec<Instance> {
        let layout = scale::layout(ui, METRICS.cell.0);
        let mut glyphs = glyphs(METRICS);
        let frame = build(ui, &layout, &METRICS, &mut glyphs, |_| None);
        let overlay = preedit.map(|(text, cursor_utf16)| {
            let preedit = Preedit {
                text: text.to_owned(),
                cursor_utf16,
            };
            preedit::overlay(&preedit, &Anchor::of(ui, &layout), &METRICS, &mut glyphs)
        });
        frame.shown(overlay.as_deref()).concat()
    }

    /// An hl with a red foreground, which a cursor with no cursor_hl takes as its color.
    fn red() -> Value {
        map(&[color("foreground", RED)])
    }

    #[test]
    fn a_preedit_over_half_a_wide_char_leaves_the_frames_block_off_the_other_half() {
        // The block on あ covers columns 0 and 1. The preedit a, with its cursor before it, covers
        // only column 0 (issue #106).
        let cells = vec![cell("あ", 1), cell("", 1), cell("x", 0), cell("y", 0)];
        let mut ui = ui(DEFAULTS, vec![(1, red())], cells);
        cursor_at(&mut ui, (0, 0), 0);
        let right_half = (15.0, 10.0);
        let block = top_solid_at(&on_screen(&ui, None), right_half);
        assert_eq!(block, Some(rgba(RED)));
        let with_preedit = on_screen(&ui, Some(("a", 0)));
        let preedit_block = top_solid_at(&with_preedit, (5.0, 10.0));
        assert_eq!(preedit_block, Some(rgba(DEFAULTS.0)));
        assert_eq!(top_solid_at(&with_preedit, right_half), None);
    }

    #[test]
    fn a_preedit_moved_left_leaves_the_frames_block_off_the_cell_right_of_it() {
        // From the last column of the 4-column grid, か moves to columns 1 and 2, so that its end
        // cursor would take column 3. Its cursor is before か, so nothing of the preedit covers
        // column 3, where the frame's block is (issue #65).
        let cells = vec![cell("a", 0), cell("b", 0), cell("c", 0), cell("d", 1)];
        let mut ui = ui(DEFAULTS, vec![(1, red())], cells);
        cursor_at(&mut ui, (0, 3), 0);
        let last = (35.0, 10.0);
        assert_eq!(top_solid_at(&on_screen(&ui, None), last), Some(rgba(RED)));
        let with_preedit = on_screen(&ui, Some(("か", 0)));
        let preedit_block = top_solid_at(&with_preedit, (15.0, 10.0));
        assert_eq!(preedit_block, Some(rgba(DEFAULTS.0)));
        assert_eq!(top_solid_at(&with_preedit, last), None);
    }

    #[test]
    fn a_preedit_on_a_run_without_a_reserved_row_leaves_the_frames_bar_off_the_runs_span() {
        // A 1.5x run "a b" on row 0, which has no reserved row. b is in column 2, but its span is
        // 15 to 30 pixels, so the frame's bar is at 15 and the 1x preedit starts at 20.
        let mut ui = marked(
            &["a b ", "    "],
            &["apa.", "...."],
            &[('a', "NeovimGuiScale150", red()), pad()],
        );
        cursor_at(&mut ui, (0, 2), 1);
        let bar = (16.0, 10.0);
        assert_eq!(top_solid_at(&on_screen(&ui, None), bar), Some(rgba(RED)));
        let with_preedit = on_screen(&ui, Some(("a", 1)));
        let preedit_bar = top_solid_at(&with_preedit, (31.0, 10.0));
        assert_eq!(preedit_bar, Some(rgba(DEFAULTS.0)));
        assert_eq!(top_solid_at(&with_preedit, bar), None);
    }

    #[test]
    fn a_scaled_preedit_moved_left_leaves_the_frames_block_off_the_span_right_of_it() {
        // A 2x run "A" ends row 1 of the 8x2 grid, under the reserved row 0. The block on A covers
        // A's span, 60 to 80 pixels, over both rows. The preedit a at 2x moves left to 40 to 60,
        // so that its end cursor would take 60 to 80, and its cursor is before a.
        let heading = map(&[color("foreground", RED), color("background", BLUE)]);
        let mut ui = marked(
            &["        ", "      A "],
            &["pppppppp", "......ap"],
            &[('a', "NeovimGuiScale200", heading), pad()],
        );
        cursor_at(&mut ui, (1, 6), 0);
        let rows = [(70.0, 10.0), (70.0, 30.0)];
        let frame = on_screen(&ui, None);
        assert_eq!(
            rows.map(|at| top_solid_at(&frame, at)),
            [Some(rgba(RED)); 2]
        );
        let with_preedit = on_screen(&ui, Some(("a", 0)));
        let preedit_block = top_solid_at(&with_preedit, (50.0, 20.0));
        assert_eq!(preedit_block, Some(rgba(DEFAULTS.0)));
        assert_eq!(
            rows.map(|at| top_solid_at(&with_preedit, at)),
            [Some(rgba(BLUE)); 2],
            "A's background"
        );
    }

    // ---------------------------------------------------------------- image cells

    /// The text of the cell (row, col) of image `id`'s placement `cols` cells wide (spec.md
    /// 「画像の印」).
    fn image_cell(id: u16, row: u16, col: u16, cols: u16) -> String {
        let digits = |n: u16| [n / 112, n % 112].map(|d| char::from_u32(0x300 + u32::from(d)));
        let marks = [id, row, col, cols].into_iter().flat_map(digits);
        std::iter::once(' ').chain(marks.flatten()).collect()
    }

    fn image_hl(attr: Value) -> (char, &'static str, Value) {
        ('i', "NeovimGuiImage", attr)
    }

    fn spaces(cols: usize) -> Vec<String> {
        vec![" ".to_owned(); cols]
    }

    fn frame_with(ui: &Ui, natural: &[(u16, (f64, f64))]) -> Vec<Instance> {
        let layout = scale::layout(ui, METRICS.cell.0);
        let lookup = |id| {
            natural
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, size)| *size)
        };
        build(ui, &layout, &METRICS, &mut glyphs(METRICS), lookup).instances
    }

    fn pieces(frame: &[Instance]) -> Vec<(u32, [f32; 4], [f32; 4])> {
        of_kind(frame, Kind::Image)
            .iter()
            .map(|i| (i.image, i.rect, i.atlas))
            .collect()
    }

    #[test]
    fn an_image_draws_no_wider_than_its_natural_size_from_the_placements_top_left() {
        let row = |r: u16| {
            let mut texts = spaces(1);
            texts.extend((0..4).map(|c| image_cell(7, r, c, 4)));
            texts
        };
        let ui = marked_cells(
            &[row(0), row(1)],
            &[".iiii", ".iiii"],
            &[image_hl(map(&[flag("bold")]))],
        );
        let frame = frame_with(&ui, &[(7, (25.0, 15.0))]);
        assert_eq!(
            pieces(&frame),
            [
                (7, [10.0, 0.0, 10.0, 15.0], [0.0, 0.0, 0.4, 1.0]),
                (7, [20.0, 0.0, 10.0, 15.0], [0.4, 0.0, 0.4, 1.0]),
                (7, [30.0, 0.0, 5.0, 15.0], [0.8, 0.0, 0.2, 1.0]),
            ]
        );
    }

    #[test]
    fn an_image_wider_than_its_placement_shrinks_to_it_and_keeps_its_shape() {
        let rows: Vec<Vec<String>> = (0..3)
            .map(|r| (0..2).map(|c| image_cell(3, r, c, 2)).collect())
            .collect();
        let ui = marked_cells(
            &rows,
            &["ii", "ii", "ii"],
            &[image_hl(map(&[flag("bold")]))],
        );
        let frame = frame_with(&ui, &[(3, (100.0, 150.0))]);
        let (third, two_thirds) = ((1.0f64 / 3.0) as f32, (2.0f64 / 3.0) as f32);
        assert_eq!(
            pieces(&frame),
            [
                (3, [0.0, 0.0, 10.0, 20.0], [0.0, 0.0, 0.5, two_thirds]),
                (3, [10.0, 0.0, 10.0, 20.0], [0.5, 0.0, 0.5, two_thirds]),
                (3, [0.0, 20.0, 10.0, 10.0], [0.0, two_thirds, 0.5, third]),
                (3, [10.0, 20.0, 10.0, 10.0], [0.5, two_thirds, 0.5, third]),
            ]
        );
    }

    #[test]
    fn an_image_cell_draws_its_background_and_piece_but_no_text_or_lines() {
        let attr = map(&[
            flag("underline"),
            flag("strikethrough"),
            color("background", RED),
        ]);
        let texts = |text: String| vec![vec![text]];
        let shown = |text: String| {
            let ui = marked_cells(&texts(text), &["i"], &[image_hl(attr.clone())]);
            kinds_rects_colors(&frame_with(&ui, &[(1, (10.0, 20.0))]))
        };
        let background = (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(RED));
        let piece = (Kind::Image, [0.0, 0.0, 10.0, 20.0], [1.0; 4]);
        assert_eq!(shown(image_cell(1, 0, 0, 1)), [background, piece]);
        assert_eq!(shown(image_cell(2, 0, 0, 1)), [background]);
        let seven: String = image_cell(1, 0, 0, 1).chars().take(8).collect();
        assert_eq!(shown(seven), [background]);
    }

    #[test]
    fn pieces_draw_after_the_backgrounds_one_image_after_another() {
        let row = vec![
            image_cell(2, 0, 0, 2),
            image_cell(1, 0, 0, 2),
            image_cell(2, 0, 1, 2),
            image_cell(1, 0, 1, 2),
            "x".to_owned(),
        ];
        let ui = marked_cells(
            &[row],
            &["iiiib"],
            &[
                image_hl(map(&[flag("bold")])),
                ('b', "Search", map(&[color("background", BLUE)])),
            ],
        );
        let frame = frame_with(&ui, &[(1, (20.0, 20.0)), (2, (20.0, 20.0))]);
        let order: Vec<(Kind, u32, f32)> =
            frame.iter().map(|i| (i.kind, i.image, i.rect[0])).collect();
        assert_eq!(
            order,
            [
                (Kind::Solid, 0, 40.0),
                (Kind::Image, 1, 10.0),
                (Kind::Image, 1, 30.0),
                (Kind::Image, 2, 0.0),
                (Kind::Image, 2, 20.0),
                (Kind::Mask, 0, 42.0),
            ]
        );
        assert_eq!(
            draws(&frame),
            [
                Draw {
                    instances: 0..1,
                    texture: Texture::Atlas
                },
                Draw {
                    instances: 1..3,
                    texture: Texture::Image(1)
                },
                Draw {
                    instances: 3..5,
                    texture: Texture::Image(2)
                },
                Draw {
                    instances: 5..6,
                    texture: Texture::Atlas
                },
            ]
        );
    }

    #[test]
    fn a_frame_and_a_preedit_without_images_are_one_draw() {
        let ui = ui(DEFAULTS, vec![], vec![cell("a", 0), cell("b", 0)]);
        let frame = frame_with(&ui, &[]);
        let preedit = [Instance::solid([0.0; 4], 0)];
        assert_eq!(
            draws(frame.iter().chain(&preedit)),
            [Draw {
                instances: 0..frame.len() + 1,
                texture: Texture::Atlas
            }]
        );
    }

    #[test]
    fn the_block_cursor_on_an_image_cell_draws_no_text_again() {
        let mut ui = marked_cells(
            &[vec![image_cell(1, 0, 0, 1), "x".to_owned()]],
            &["i."],
            &[image_hl(map(&[flag("bold")]))],
        );
        cursor_at(&mut ui, (0, 0), 0);
        let block = (Kind::Solid, [0.0, 0.0, 10.0, 20.0], rgba(DEFAULTS.0));
        assert_eq!(cursor_of(&mut ui), [block]);
        cursor_at(&mut ui, (0, 1), 0);
        let kinds: Vec<Kind> = cursor_of(&mut ui)
            .iter()
            .map(|(kind, _, _)| *kind)
            .collect();
        assert_eq!(kinds, [Kind::Solid, Kind::Mask]);
    }

    #[test]
    fn a_piece_over_a_run_draws_after_the_runs_glyphs_and_its_own_background() {
        let space = || " ".to_owned();
        let rows = [
            vec![image_cell(1, 0, 0, 1), space(), space(), space()],
            ["A", " ", "B", " "].map(str::to_owned).to_vec(),
            vec![image_cell(2, 0, 0, 1), space(), space(), space()],
        ];
        let ui = marked_cells(
            &rows,
            &["ippp", "apap", "i..."],
            &[
                ('a', "NeovimGuiScale200", map(&[flag("bold")])),
                pad(),
                image_hl(map(&[color("background", GREEN)])),
            ],
        );
        let frame = frame_with(&ui, &[(1, (10.0, 20.0)), (2, (10.0, 20.0))]);
        let order: Vec<(Kind, u32, [f32; 2])> = frame
            .iter()
            .map(|i| (i.kind, i.image, [i.rect[0], i.rect[1]]))
            .collect();
        assert_eq!(
            order,
            [
                (Kind::Solid, 0, [0.0, 40.0]),
                (Kind::Image, 2, [0.0, 40.0]),
                (Kind::Mask, 0, [2.0, 18.0]),
                (Kind::Mask, 0, [22.0, 18.0]),
                (Kind::Solid, 0, [0.0, 0.0]),
                (Kind::Image, 1, [0.0, 0.0]),
            ]
        );
    }
}
