use std::borrow::Cow;
use std::str;

use crate::rpc::{self, Entries, Items, Message, Value, ValueRef};

#[derive(Debug, Clone, PartialEq)]
pub struct HlAttr {
    pub foreground: Option<u32>,
    pub background: Option<u32>,
    pub special: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub undercurl: bool,
    pub strikethrough: bool,
    pub reverse: bool,
    pub dim: bool,
    pub conceal: bool,
    pub overline: bool,
    pub blend: u8,
    pub scale: Scale,
    /// Whether a plugin marked the cell as part of an image (spec.md 「画像の印」).
    pub image: bool,
    /// Never drawn. Only the answer to `neovim_gui_url` reads it (spec.md 「リンク」).
    pub url: Option<String>,
}

/// The scale marker that a plugin puts on a cell through the name of a highlight group (spec.md
/// 「倍率の印」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    None,
    /// 101 to 200: the scale times 100.
    Enlarge(u16),
    /// 50 to 99: the scale times 100.
    Shrink(u16),
    /// A cell that a plugin left blank for the larger glyphs.
    Pad,
}

const PLAIN: HlAttr = HlAttr {
    foreground: None,
    background: None,
    special: None,
    bold: false,
    italic: false,
    underline: false,
    undercurl: false,
    strikethrough: false,
    reverse: false,
    dim: false,
    conceal: false,
    overline: false,
    blend: 0,
    scale: Scale::None,
    image: false,
    url: None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Horizontal(u8),
    Vertical(u8),
}

struct ModeInfo {
    shape: CursorShape,
    attr_id: u32,
}

/// Whether `msg` is a redraw notification that contains `flush`, which is what `Ui::handle`
/// returns for it.
pub fn flushes(msg: &Message<'_>) -> bool {
    match msg {
        Message::Notification { method, params } if method == "redraw" => params
            .items()
            .into_iter()
            .flatten()
            .filter_map(ValueRef::items)
            .any(|mut batch| {
                batch
                    .next()
                    .and_then(ValueRef::as_str)
                    .is_some_and(|name| name == "flush")
            }),
        _ => false,
    }
}

/// The first `N` items, or None when there are fewer. Reading an item skips every item before
/// it, so a call is read no further than the last arg that `Ui::apply` uses: grid_line's cells
/// are never skipped (D54).
fn first<'a, const N: usize>(items: &mut Items<'a>) -> Option<[ValueRef<'a>; N]> {
    let mut values = [ValueRef::NIL; N];
    for slot in &mut values {
        *slot = items.next()?;
    }
    Some(values)
}

#[derive(Default)]
pub struct Ui {
    grid: Grid,
    hl: Vec<HlAttr>,
    default_colors: (u32, u32, u32),
    cursor: (u16, u16),
    busy: bool,
    mode: String,
    mode_idx: usize,
    cmdtype: String,
    cursor_style_enabled: bool,
    mode_info: Vec<ModeInfo>,
    guifont: String,
    linespace: i64,
    title: String,
    mouse: bool,
    mousemoveevent: bool,
}

impl Ui {
    pub fn new() -> Ui {
        Ui::default()
    }

    /// Returns true when `msg` was a redraw notification that contained `flush`.
    pub fn handle(&mut self, msg: &Message<'_>) -> bool {
        let Message::Notification { method, params } = msg else {
            return false;
        };
        let mut params = params.items().into_iter().flatten();
        match &**method {
            "redraw" => {
                let mut flushed = false;
                for mut batch in params.filter_map(ValueRef::items) {
                    let Some(name) = batch.next().and_then(ValueRef::as_str) else {
                        continue;
                    };
                    flushed |= name == "flush";
                    for call in batch.filter_map(ValueRef::items) {
                        self.apply(&name, call);
                    }
                }
                flushed
            }
            "neovim_gui_cmdtype" => {
                if let Some(cmdtype) = params.next().and_then(ValueRef::as_str) {
                    self.cmdtype = cmdtype.into_owned();
                }
                false
            }
            _ => false,
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.grid.cols, self.grid.rows)
    }

    pub fn cell(&self, row: u16, col: u16) -> &str {
        self.grid.at(row, col).text.as_str()
    }

    pub fn hl(&self, row: u16, col: u16) -> &HlAttr {
        let id = self.grid.at(row, col).hl as usize;
        self.hl.get(id).unwrap_or(&PLAIN)
    }

    pub fn default_colors(&self) -> (u32, u32, u32) {
        self.default_colors
    }

    pub fn cursor(&self) -> (u16, u16) {
        self.cursor
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    pub fn cmdtype(&self) -> &str {
        &self.cmdtype
    }

    pub fn guifont(&self) -> &str {
        &self.guifont
    }

    pub fn linespace(&self) -> i64 {
        self.linespace
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.mode_info()
            .map_or(CursorShape::Block, |info| info.shape)
    }

    pub fn cursor_hl(&self) -> Option<&HlAttr> {
        match self.mode_info()?.attr_id {
            0 => None,
            id => Some(self.hl.get(id as usize).unwrap_or(&PLAIN)),
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Whether nvim's last word was `mouse_on` rather than `mouse_off`, so the GUI sends the mouse
    /// (spec.md 「送るとき」).
    pub fn mouse(&self) -> bool {
        self.mouse
    }

    pub fn mousemoveevent(&self) -> bool {
        self.mousemoveevent
    }

    /// The answer to nvim's request `id`: the url of a cell for `neovim_gui_url`, and an error for
    /// any other method (spec.md 「メッセージの形」, 「リンク」).
    pub fn reply(&self, id: u32, method: &str, params: ValueRef<'_>) -> Vec<u8> {
        if method != "neovim_gui_url" {
            return rpc::encode_error(id, "neovim-gui does not handle requests");
        }
        let Some((row, col)) = row_col(params) else {
            return rpc::encode_error(id, "neovim_gui_url takes a row and a col");
        };
        // Ui::hl asserts on a cell outside the grid. A row or a col past u16 is outside any grid.
        let (cols, rows) = self.size();
        let inside = |n: u64, len: u16| u16::try_from(n).ok().filter(|&n| n < len);
        let url = match (inside(row, rows), inside(col, cols)) {
            (Some(row), Some(col)) => self.hl(row, col).url.clone(),
            _ => None,
        };
        let answer = Value::Array(vec![
            Value::Int(1),
            Value::Int(i64::from(id)),
            Value::Nil,
            url.map_or(Value::Nil, Value::Str),
        ]);
        rpc::encode_value(&answer)
    }

    /// Whether any hl enlarges, so the grid may hold a run (spec.md 「拡大の並び」).
    pub(crate) fn enlarges(&self) -> bool {
        self.hl
            .iter()
            .any(|hl| matches!(hl.scale, Scale::Enlarge(_)))
    }

    /// The mode_info entry that shapes the cursor, or None when the GUI picks the shape itself.
    fn mode_info(&self) -> Option<&ModeInfo> {
        if !self.cursor_style_enabled {
            return None;
        }
        self.mode_info.get(self.mode_idx)
    }

    fn apply(&mut self, name: &str, mut call: Items<'_>) -> Option<()> {
        let call = &mut call;
        match name {
            "grid_resize" => {
                let [_, cols, rows] = first(call)?;
                self.grid.resize(cols.as_int()?, rows.as_int()?);
            }
            "grid_clear" => self.grid.cells.fill(Cell::BLANK),
            "grid_line" => {
                let [_, row, col, cells] = first(call)?;
                self.grid
                    .line(row.as_int()?, col.as_int()?, cells.items()?)?;
            }
            "grid_scroll" => {
                let [_, top, bot, left, right, rows] = first(call)?;
                self.grid.scroll(
                    top.as_int()?,
                    bot.as_int()?,
                    left.as_int()?,
                    right.as_int()?,
                    rows.as_int()?,
                );
            }
            "grid_cursor_goto" => {
                let [_, row, col] = first(call)?;
                self.cursor = (row.as_int()?, col.as_int()?);
            }
            "default_colors_set" => {
                let [fg, bg, sp] = first(call)?;
                self.default_colors = (fg.as_int()?, bg.as_int()?, sp.as_int()?);
            }
            "hl_attr_define" => {
                let [id, rgb_attr] = first(call)?;
                let id: usize = id.as_int()?;
                let info = call.nth(1);
                let image = group_names(info).any(|name| name == "NeovimGuiImage");
                let attr = HlAttr {
                    scale: if image { Scale::None } else { scale(info) },
                    image,
                    ..hl_attr(rgb_attr.entries()?)?
                };
                if self.hl.len() <= id {
                    self.hl.resize(id + 1, PLAIN);
                }
                self.hl[id] = attr;
            }
            "mode_info_set" => {
                let [enabled, mode_info] = first(call)?;
                self.cursor_style_enabled = enabled.as_bool()?;
                self.mode_info = mode_info.items()?.map(mode_info_entry).collect();
            }
            "mode_change" => {
                let [mode, mode_idx] = first(call)?;
                self.mode = mode.as_str()?.into_owned();
                self.mode_idx = mode_idx.as_int()?;
            }
            "busy_start" => self.busy = true,
            "busy_stop" => self.busy = false,
            "mouse_on" => self.mouse = true,
            "mouse_off" => self.mouse = false,
            "option_set" => {
                let [name, value] = first(call)?;
                match &*name.as_str()? {
                    "guifont" => self.guifont = value.as_str()?.into_owned(),
                    "linespace" => self.linespace = value.as_int()?,
                    "mousemoveevent" => self.mousemoveevent = value.as_bool()?,
                    _ => {}
                }
            }
            "set_title" => {
                let [title] = first(call)?;
                self.title = title.as_str()?.into_owned();
            }
            _ => {}
        }
        Some(())
    }
}

/// The row and the col of a `neovim_gui_url` request: exactly two integers, each 0 or more (spec.md
/// 「リンク」).
fn row_col(params: ValueRef<'_>) -> Option<(u64, u64)> {
    let mut params = params.items()?;
    let [row, col] = first(&mut params)?;
    if params.next().is_some() {
        return None;
    }
    Some((row.as_int()?, col.as_int()?))
}

fn hl_attr(rgb_attr: Entries<'_>) -> Option<HlAttr> {
    let mut attr = PLAIN;
    for (key, value) in rgb_attr {
        match &*key.as_str()? {
            "foreground" => attr.foreground = Some(value.as_int()?),
            "background" => attr.background = Some(value.as_int()?),
            "special" => attr.special = Some(value.as_int()?),
            "bold" => attr.bold = value.as_bool()?,
            "italic" => attr.italic = value.as_bool()?,
            // The TUI draws these as underline on a terminal without extended underlines (spec.md
            // 「core の公開 API」).
            "underline" | "underdouble" | "underdotted" | "underdashed" => {
                attr.underline |= value.as_bool()?;
            }
            "undercurl" => attr.undercurl = value.as_bool()?,
            "strikethrough" => attr.strikethrough = value.as_bool()?,
            // The TUI's terminfo sends both as SGR 7 (spec.md 「core の公開 API」).
            "reverse" | "standout" => attr.reverse |= value.as_bool()?,
            "dim" => attr.dim = value.as_bool()?,
            "conceal" => attr.conceal = value.as_bool()?,
            "overline" => attr.overline = value.as_bool()?,
            "blend" => attr.blend = value.as_int()?,
            "url" => attr.url = Some(value.as_str()?.into_owned()),
            _ => {}
        }
    }
    Some(attr)
}

/// The marker that hl_attr_define's `info` names: the first scale name, or else Pad when a group
/// is NeovimGuiScalePad. Any other name, and an info of any other shape, marks nothing (spec.md
/// 「倍率の印」).
fn scale(info: Option<ValueRef<'_>>) -> Scale {
    let mut pad = false;
    for name in group_names(info) {
        match marker(&name) {
            Some(Scale::Pad) => pad = true,
            Some(scale) => return scale,
            None => {}
        }
    }
    if pad { Scale::Pad } else { Scale::None }
}

fn group_names<'a>(info: Option<ValueRef<'a>>) -> impl Iterator<Item = Cow<'a, str>> {
    info.and_then(ValueRef::items)
        .into_iter()
        .flatten()
        .filter_map(|item| field(item, "hi_name")?.as_str())
}

fn marker(name: &str) -> Option<Scale> {
    let rest = name.strip_prefix("NeovimGuiScale")?;
    if rest == "Pad" {
        return Some(Scale::Pad);
    }
    if rest.len() != 3 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match rest.parse().ok()? {
        n @ 101..=200 => Some(Scale::Enlarge(n)),
        n @ 50..=99 => Some(Scale::Shrink(n)),
        _ => None,
    }
}

/// The value of key `name` in the map `entry`.
fn field<'a>(entry: ValueRef<'a>, name: &str) -> Option<ValueRef<'a>> {
    entry
        .entries()?
        .find(|(key, _)| key.as_str().as_deref() == Some(name))
        .map(|(_, value)| value)
}

/// Reads cursor_shape, cell_percentage, and attr_id. Everything else in the entry is ignored.
fn mode_info_entry(entry: ValueRef<'_>) -> ModeInfo {
    let field = |name: &str| field(entry, name);
    let percentage = || field("cell_percentage")?.as_int();
    let shape = match field("cursor_shape").and_then(ValueRef::as_str).as_deref() {
        Some("horizontal") => percentage().map(CursorShape::Horizontal),
        Some("vertical") => percentage().map(CursorShape::Vertical),
        _ => None,
    };
    ModeInfo {
        shape: shape.unwrap_or(CursorShape::Block),
        attr_id: field("attr_id").and_then(ValueRef::as_int).unwrap_or(0),
    }
}

#[derive(Default)]
struct Grid {
    cols: u16,
    rows: u16,
    cells: Vec<Cell>,
}

impl Grid {
    fn at(&self, row: u16, col: u16) -> &Cell {
        assert!(
            row < self.rows && col < self.cols,
            "cell ({row}, {col}) is outside the {}x{} grid",
            self.cols,
            self.rows
        );
        &self.cells[usize::from(row) * usize::from(self.cols) + usize::from(col)]
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let mut cells = vec![Cell::BLANK; usize::from(cols) * usize::from(rows)];
        let keep = usize::from(cols.min(self.cols));
        for r in 0..usize::from(rows.min(self.rows)) {
            let old = r * usize::from(self.cols);
            let new = r * usize::from(cols);
            cells[new..new + keep].copy_from_slice(&self.cells[old..old + keep]);
        }
        *self = Grid { cols, rows, cells };
    }

    fn line(&mut self, row: u16, col: u16, cells: Items<'_>) -> Option<()> {
        let width = usize::from(self.cols);
        let start = usize::from(row) * width;
        let line = self.cells.get_mut(start..start + width)?;
        let mut col = usize::from(col);
        let mut hl = 0;
        for cell in cells {
            let mut cell = cell.items()?;
            let text = CellText::new(&cell.next()?.as_str()?);
            if let Some(id) = cell.next() {
                hl = id.as_int()?;
            }
            let repeat = match cell.next() {
                Some(n) => n.as_int()?,
                None => 1,
            };
            let end = col.saturating_add(repeat);
            line[col.min(width)..end.min(width)].fill(Cell { text, hl });
            col = end;
        }
        Some(())
    }

    fn scroll(&mut self, top: usize, bot: usize, left: usize, right: usize, rows: i64) {
        let width = usize::from(self.cols);
        let bot = bot.min(usize::from(self.rows));
        let right = right.min(width);
        let left = left.min(right);
        let n = rows.unsigned_abs() as usize;
        let mut copy_row = |dst: usize, src: usize| {
            self.cells
                .copy_within(src * width + left..src * width + right, dst * width + left);
        };
        if rows > 0 {
            (top..bot.saturating_sub(n)).for_each(|r| copy_row(r, r + n));
        } else {
            (top.saturating_add(n)..bot)
                .rev()
                .for_each(|r| copy_row(r, r - n));
        }
    }
}

#[derive(Clone, Copy)]
struct Cell {
    text: CellText,
    hl: u32,
}

impl Cell {
    const BLANK: Cell = Cell {
        text: CellText::SPACE,
        hl: 0,
    };
}

/// nvim sends at most 31 bytes of text for one cell (spec.md 「UI の状態」).
const INLINE: usize = 31;

#[derive(Clone, Copy)]
struct CellText {
    len: u8,
    bytes: [u8; INLINE],
}

impl CellText {
    const SPACE: CellText = {
        let mut bytes = [0; INLINE];
        bytes[0] = b' ';
        CellText { len: 1, bytes }
    };

    fn new(text: &str) -> CellText {
        let text = &text[..text.floor_char_boundary(INLINE)];
        let mut bytes = [0; INLINE];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        CellText {
            len: text.len() as u8,
            bytes,
        }
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("CellText holds a whole str")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{Decoder, Value, encode_value};

    fn int(n: i64) -> Value {
        Value::Int(n)
    }

    fn str(s: &str) -> Value {
        Value::Str(s.to_owned())
    }

    fn redraw(events: Vec<(&str, Vec<Value>)>) -> Value {
        let batch =
            |(name, args): (&str, Vec<Value>)| Value::Array(vec![str(name), Value::Array(args)]);
        let params = events.into_iter().map(batch).collect();
        Value::Array(vec![int(2), str("redraw"), Value::Array(params)])
    }

    /// What `Ui::handle` and `flushes` return for the message `msg`, sent as nvim sends it.
    fn handle(ui: &mut Ui, msg: Value) -> (bool, bool) {
        let mut decoder = Decoder::new();
        decoder.push(&encode_value(&msg));
        let mut messages = decoder.messages();
        let (Some(msg), None) = (messages.next(), messages.next()) else {
            panic!("{msg:?} is not one message");
        };
        (ui.handle(&msg), flushes(&msg))
    }

    fn grid_line(row: i64, col: i64, cells: Vec<Value>) -> (&'static str, Vec<Value>) {
        let args = vec![
            int(1),
            int(row),
            int(col),
            Value::Array(cells),
            Value::Bool(false),
        ];
        ("grid_line", args)
    }

    fn letters() -> Ui {
        let mut ui = Ui::new();
        let mut events = vec![("grid_resize", vec![int(1), int(4), int(3)])];
        for (row, text) in ["abcd", "efgh", "ijkl"].into_iter().enumerate() {
            let cells = text
                .chars()
                .map(|c| Value::Array(vec![str(&c.to_string())]))
                .collect();
            events.push(grid_line(row as i64, 0, cells));
        }
        handle(&mut ui, redraw(events));
        ui
    }

    fn rows(ui: &Ui) -> Vec<String> {
        let (cols, rows) = ui.size();
        (0..rows)
            .map(|row| (0..cols).map(|col| ui.cell(row, col)).collect())
            .collect()
    }

    #[test]
    fn handle_and_flushes_are_true_only_for_a_redraw_with_flush() {
        let cmdtype = Value::Array(vec![
            int(2),
            str("neovim_gui_cmdtype"),
            Value::Array(vec![str(":")]),
        ]);
        let response = Value::Array(vec![
            int(1),
            int(1),
            Value::Nil,
            Value::Array(vec![str("flush")]),
        ]);
        let busy_stop_start_flush = redraw(vec![
            ("busy_stop", vec![]),
            ("busy_start", vec![]),
            ("flush", vec![]),
        ]);
        let mut ui = Ui::new();
        for (msg, flush) in [
            (busy_stop_start_flush, true),
            (redraw(vec![("busy_start", vec![])]), false),
            (cmdtype, false),
            (response, false),
        ] {
            let what = format!("{msg:?}");
            assert_eq!(handle(&mut ui, msg), (flush, flush), "{what}");
        }
        assert_eq!(ui.cmdtype(), ":");
    }

    #[test]
    fn grid_resize_keeps_the_cells_inside_both_sizes_and_blanks_the_rest() {
        let mut ui = letters();
        handle(
            &mut ui,
            redraw(vec![("grid_resize", vec![int(1), int(3), int(4)])]),
        );
        assert_eq!(rows(&ui), ["abc", "efg", "ijk", "   "]);
        handle(
            &mut ui,
            redraw(vec![("grid_resize", vec![int(1), int(5), int(2)])]),
        );
        assert_eq!(rows(&ui), ["abc  ", "efg  "]);
    }

    #[test]
    fn grid_line_writes_nothing_outside_the_grid() {
        let mut ui = letters();
        let x = Value::Array(vec![str("x"), int(0), int(5)]);
        handle(
            &mut ui,
            redraw(vec![
                grid_line(1, 2, vec![x.clone()]),
                grid_line(3, 0, vec![x.clone()]),
                grid_line(0, 6, vec![x]),
            ]),
        );
        assert_eq!(rows(&ui), ["abcd", "efxx", "ijkl"]);
    }

    #[test]
    fn grid_scroll_moves_only_the_part_of_its_range_inside_the_grid() {
        let scroll = |rows: i64| {
            let args = [1, 0, 10, 1, 10, rows, 0].map(int).to_vec();
            redraw(vec![("grid_scroll", args)])
        };
        let mut ui = letters();
        handle(&mut ui, scroll(1));
        assert_eq!(rows(&ui), ["afgh", "ejkl", "ijkl"]);
        let mut ui = letters();
        handle(&mut ui, scroll(-1));
        assert_eq!(rows(&ui), ["abcd", "ebcd", "ifgh"]);
    }

    #[test]
    fn grid_scroll_by_no_rows_or_over_no_columns_changes_nothing() {
        let scroll = |left: i64, right: i64, rows: i64| {
            let args = [1, 0, 3, left, right, rows, 0].map(int).to_vec();
            redraw(vec![("grid_scroll", args)])
        };
        let mut ui = letters();
        handle(&mut ui, scroll(0, 4, 0));
        handle(&mut ui, scroll(3, 1, 1));
        handle(&mut ui, scroll(9, 4, -1));
        handle(&mut ui, scroll(9, 12, 1));
        assert_eq!(rows(&ui), ["abcd", "efgh", "ijkl"]);
    }

    #[test]
    fn a_cell_keeps_at_most_31_bytes_of_text_and_cuts_between_characters() {
        let mut ui = letters();
        let fits = format!("a{}", "\u{301}".repeat(15));
        let long = format!("\u{304b}{}", "\u{3099}".repeat(10));
        let cell = |text: &str| Value::Array(vec![str(text)]);
        handle(
            &mut ui,
            redraw(vec![grid_line(0, 0, vec![cell(&fits), cell(&long)])]),
        );
        assert_eq!(ui.cell(0, 0), fits);
        assert_eq!(ui.cell(0, 1), &long[..30]);
        assert_eq!(ui.cell(0, 2), "c");
    }

    fn marked(infos: &[&[&str]]) -> Ui {
        let group = |name: &str| {
            Value::Map(vec![
                (str("kind"), str("syntax")),
                (str("hi_name"), str(name)),
            ])
        };
        let mut events = vec![("grid_resize", vec![int(1), int(infos.len() as i64), int(1)])];
        let mut cells = Vec::new();
        for (id, names) in (1..).zip(infos) {
            let info = Value::Array(names.iter().map(|name| group(name)).collect());
            let args = vec![int(id), Value::Map(vec![]), Value::Map(vec![]), info];
            events.push(("hl_attr_define", args));
            cells.push(Value::Array(vec![str("x"), int(id)]));
        }
        events.push(grid_line(0, 0, cells));
        let mut ui = Ui::new();
        handle(&mut ui, redraw(events));
        ui
    }

    #[test]
    fn the_first_scale_name_in_info_marks_the_hl_and_pad_marks_it_only_without_one() {
        let cases: [(&[&str], Scale); 7] = [
            (&["Visual", "NeovimGuiScale175"], Scale::Enlarge(175)),
            (
                &["NeovimGuiScalePad", "NeovimGuiScale050"],
                Scale::Shrink(50),
            ),
            (
                &["NeovimGuiScale200", "NeovimGuiScale101"],
                Scale::Enlarge(200),
            ),
            (
                &["NeovimGuiScale100", "NeovimGuiScale099"],
                Scale::Shrink(99),
            ),
            (&["NeovimGuiScale1x0", "NeovimGuiScalePad"], Scale::Pad),
            (&["NeovimGuiScale+99", "NeovimGuiScalepad"], Scale::None),
            (&[], Scale::None),
        ];
        let ui = marked(&cases.map(|(names, _)| names));
        for (col, (names, scale)) in cases.iter().enumerate() {
            assert_eq!(ui.hl(0, col as u16).scale, *scale, "{names:?}");
        }
    }

    #[test]
    fn neovim_gui_image_anywhere_in_info_marks_an_image_with_no_scale() {
        let cases: [(&[&str], bool, Scale); 6] = [
            (&["NeovimGuiImage"], true, Scale::None),
            (&["NeovimGuiScale175", "NeovimGuiImage"], true, Scale::None),
            (&["NeovimGuiImage", "NeovimGuiScalePad"], true, Scale::None),
            (
                &["NeovimGuiImageX", "NeovimGuiScale175"],
                false,
                Scale::Enlarge(175),
            ),
            (&["NeovimGuiImag", "neovimguiimage"], false, Scale::None),
            (&[], false, Scale::None),
        ];
        let ui = marked(&cases.map(|(names, _, _)| names));
        for (col, (names, image, scale)) in cases.iter().enumerate() {
            let hl = ui.hl(0, col as u16);
            assert_eq!((hl.image, hl.scale), (*image, *scale), "{names:?}");
        }
    }

    /// What `ui` answers to nvim's request `id` for `method` with `params`, sent as nvim sends it.
    fn reply(ui: &Ui, id: i64, method: &str, params: Vec<Value>) -> Vec<u8> {
        let request = Value::Array(vec![int(0), int(id), str(method), Value::Array(params)]);
        let mut decoder = Decoder::new();
        decoder.push(&encode_value(&request));
        let Some(Message::Request { id, method, params }) = decoder.messages().next() else {
            panic!("{request:?} is not a request");
        };
        ui.reply(id, &method, params)
    }

    const EXAMPLE: &str = "https://example.com";

    /// A 4x2 grid whose row 0 is `ab` with an hl whose url is EXAMPLE, then `cd` with hl 0.
    fn linked() -> Ui {
        let mut ui = Ui::new();
        let url = Value::Map(vec![(str("url"), str(EXAMPLE))]);
        let define = vec![int(1), url, Value::Map(vec![]), Value::Array(vec![])];
        let cells = vec![
            Value::Array(vec![str("a"), int(1)]),
            Value::Array(vec![str("b")]),
            Value::Array(vec![str("c"), int(0)]),
            Value::Array(vec![str("d")]),
        ];
        handle(
            &mut ui,
            redraw(vec![
                ("grid_resize", vec![int(1), int(4), int(2)]),
                ("hl_attr_define", define),
                grid_line(0, 0, cells),
                ("flush", vec![]),
            ]),
        );
        ui
    }

    /// `[1, id, nil, "https://example.com"]` for an id under 128.
    fn example_answer(id: u8) -> Vec<u8> {
        [&[0x94, 0x01, id, 0xc0, 0xa0 | 19][..], EXAMPLE.as_bytes()].concat()
    }

    /// `[1, id, nil, nil]` for an id under 128.
    fn nil_answer(id: u8) -> [u8; 5] {
        [0x94, 0x01, id, 0xc0, 0xc0]
    }

    #[test]
    fn reply_answers_neovim_gui_url_with_the_url_of_the_cell_or_nil() {
        let ui = linked();
        let url = |id: i64, row: i64, col: i64| {
            reply(&ui, id, "neovim_gui_url", vec![int(row), int(col)])
        };
        assert_eq!(url(1, 0, 0), example_answer(1));
        assert_eq!(url(2, 0, 1), example_answer(2));
        assert_eq!(url(3, 0, 2), nil_answer(3));
        assert_eq!(url(4, 1, 0), nil_answer(4));
        // msgid 300 is a uint 16.
        let mut answer = vec![0x94, 0x01, 0xcd, 0x01, 0x2c, 0xc0, 0xa0 | 19];
        answer.extend_from_slice(EXAMPLE.as_bytes());
        assert_eq!(url(300, 0, 1), answer);
    }

    #[test]
    fn reply_answers_nil_for_a_cell_outside_the_grid() {
        let ui = linked();
        let cells = [
            (2, 0),
            (0, 4),
            (65_535, 0),
            (0, 65_536),
            (70_000, 70_000),
            (i64::MAX, i64::MAX),
        ];
        for (row, col) in cells {
            assert_eq!(
                reply(&ui, 5, "neovim_gui_url", vec![int(row), int(col)]),
                nil_answer(5),
                "({row}, {col})"
            );
        }
    }

    #[test]
    fn reply_answers_an_error_unless_neovim_gui_url_gets_two_integers_of_0_or_more() {
        let ui = linked();
        let error = [
            &[0x94, 0x01, 0x06, 0xd9, 36][..],
            b"neovim_gui_url takes a row and a col",
            &[0xc0],
        ]
        .concat();
        let cases = [
            vec![Value::Float(0.0), int(0)],
            vec![int(0), Value::Float(1.0)],
            vec![str("0"), int(0)],
            vec![int(0), str("1")],
            vec![int(-1), int(0)],
            vec![int(0), int(-1)],
            vec![int(i64::MIN), int(0)],
            vec![Value::Nil, int(0)],
            vec![],
            vec![int(0)],
            vec![int(0), int(1), int(2)],
        ];
        for params in cases {
            let what = format!("{params:?}");
            assert_eq!(reply(&ui, 6, "neovim_gui_url", params), error, "{what}");
        }
    }

    #[test]
    fn reply_refuses_every_other_request() {
        let ui = linked();
        let refusal = [
            &[0x94, 0x01, 0x08, 0xd9, 35][..],
            b"neovim-gui does not handle requests",
            &[0xc0],
        ]
        .concat();
        for method in ["gui_query", "neovim_gui_url ", "Neovim_gui_url", ""] {
            assert_eq!(
                reply(&ui, 8, method, vec![int(0), int(1)]),
                refusal,
                "{method:?}"
            );
        }
    }

    #[test]
    fn reply_counts_every_grid_line_before_the_request_even_before_its_flush() {
        let mut ui = linked();
        let line = |cell: Value| redraw(vec![grid_line(0, 1, vec![cell])]);
        handle(&mut ui, line(Value::Array(vec![str("x"), int(0)])));
        assert_eq!(
            reply(&ui, 9, "neovim_gui_url", vec![int(0), int(1)]),
            nil_answer(9)
        );
        handle(&mut ui, line(Value::Array(vec![str("y"), int(1)])));
        assert_eq!(
            reply(&ui, 10, "neovim_gui_url", vec![int(0), int(1)]),
            example_answer(10)
        );
    }

    #[test]
    fn the_cursor_is_a_block_without_attr_id_when_nvim_leaves_the_style_to_the_gui() {
        let vertical = Value::Map(vec![
            (str("cursor_shape"), str("vertical")),
            (str("cell_percentage"), int(25)),
            (str("attr_id"), int(3)),
        ]);
        let mode_info_set = |enabled: bool| {
            let args = vec![Value::Bool(enabled), Value::Array(vec![vertical.clone()])];
            ("mode_info_set", args)
        };
        let mut ui = Ui::new();
        handle(
            &mut ui,
            redraw(vec![
                mode_info_set(true),
                ("mode_change", vec![str("insert"), int(0)]),
            ]),
        );
        assert_eq!(ui.cursor_shape(), CursorShape::Vertical(25));
        assert!(ui.cursor_hl().is_some());
        handle(&mut ui, redraw(vec![mode_info_set(false)]));
        assert_eq!(ui.cursor_shape(), CursorShape::Block);
        assert_eq!(ui.cursor_hl(), None);
    }
}
