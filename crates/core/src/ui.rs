mod msgpack;

use std::str;

use msgpack::{Decoder, Value};

pub const CMDTYPE_HOOK_LUA: &str = include_str!("cmdtype_hook.lua");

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
};

pub struct Ui {
    decoder: Decoder,
    grid: Grid,
    hl: Vec<HlAttr>,
    default_colors: (u32, u32, u32),
    cursor: (u16, u16),
    mode: String,
    cmdtype: String,
    guifont: String,
    linespace: i64,
    title: String,
}

impl Ui {
    pub fn new() -> Ui {
        Ui {
            decoder: Decoder::default(),
            grid: Grid::default(),
            hl: Vec::new(),
            default_colors: (0, 0, 0),
            cursor: (0, 0),
            mode: String::new(),
            cmdtype: String::new(),
            guifont: String::new(),
            linespace: 0,
            title: String::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.decoder.push(bytes);
        while let Some(msg) = self.decoder.next() {
            self.message(&msg);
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

    fn message(&mut self, msg: &Value) -> Option<()> {
        let [Value::Int(2), Value::Str(method), Value::Array(params)] = msg.as_array()? else {
            return None;
        };
        match method.as_str() {
            "redraw" => {
                for batch in params.iter().filter_map(Value::as_array) {
                    if let [Value::Str(name), calls @ ..] = batch {
                        for args in calls.iter().filter_map(Value::as_array) {
                            self.apply(name, args);
                        }
                    }
                }
            }
            "neovim_gui_cmdtype" => self.cmdtype = params.first()?.as_str()?.to_owned(),
            _ => {}
        }
        Some(())
    }

    fn apply(&mut self, name: &str, args: &[Value]) -> Option<()> {
        match (name, args) {
            ("grid_resize", [_, cols, rows, ..]) => {
                self.grid.resize(cols.as_int()?, rows.as_int()?);
            }
            ("grid_clear", _) => self.grid.cells.fill(Cell::BLANK),
            ("grid_line", [_, row, col, cells, ..]) => {
                self.grid
                    .line(row.as_int()?, col.as_int()?, cells.as_array()?)?;
            }
            ("grid_scroll", [_, top, bot, left, right, rows, ..]) => self.grid.scroll(
                top.as_int()?,
                bot.as_int()?,
                left.as_int()?,
                right.as_int()?,
                rows.as_int()?,
            ),
            ("grid_cursor_goto", [_, row, col, ..]) => {
                self.cursor = (row.as_int()?, col.as_int()?);
            }
            ("default_colors_set", [fg, bg, sp, ..]) => {
                self.default_colors = (fg.as_int()?, bg.as_int()?, sp.as_int()?);
            }
            ("hl_attr_define", [id, rgb_attr, ..]) => {
                let id: usize = id.as_int()?;
                let attr = hl_attr(rgb_attr.as_map()?)?;
                if self.hl.len() <= id {
                    self.hl.resize(id + 1, PLAIN);
                }
                self.hl[id] = attr;
            }
            ("mode_change", [mode, ..]) => self.mode = mode.as_str()?.to_owned(),
            ("option_set", [name, value, ..]) => match name.as_str()? {
                "guifont" => self.guifont = value.as_str()?.to_owned(),
                "linespace" => self.linespace = value.as_int()?,
                _ => {}
            },
            ("set_title", [title, ..]) => self.title = title.as_str()?.to_owned(),
            _ => {}
        }
        Some(())
    }
}

fn hl_attr(rgb_attr: &[(Value, Value)]) -> Option<HlAttr> {
    let mut attr = PLAIN;
    for (key, value) in rgb_attr {
        match key.as_str()? {
            "foreground" => attr.foreground = Some(value.as_int()?),
            "background" => attr.background = Some(value.as_int()?),
            "special" => attr.special = Some(value.as_int()?),
            "bold" => attr.bold = value.as_bool()?,
            "italic" => attr.italic = value.as_bool()?,
            "underline" => attr.underline = value.as_bool()?,
            "undercurl" => attr.undercurl = value.as_bool()?,
            "strikethrough" => attr.strikethrough = value.as_bool()?,
            "reverse" => attr.reverse = value.as_bool()?,
            _ => {}
        }
    }
    Some(attr)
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
            cells[new..new + keep].swap_with_slice(&mut self.cells[old..old + keep]);
        }
        *self = Grid { cols, rows, cells };
    }

    fn line(&mut self, row: u16, col: u16, cells: &[Value]) -> Option<()> {
        let width = usize::from(self.cols);
        let start = usize::from(row) * width;
        let line = self.cells.get_mut(start..start + width)?;
        let mut col = usize::from(col);
        let mut hl = 0;
        for cell in cells {
            let [text, rest @ ..] = cell.as_array()? else {
                return None;
            };
            let text = CellText::new(text.as_str()?);
            if let Some(id) = rest.first() {
                hl = id.as_int()?;
            }
            let repeat = match rest.get(1) {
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
        let n = rows.unsigned_abs() as usize;
        let mut copy_row = |dst: usize, src: usize| {
            for c in left..right {
                self.cells[dst * width + c] = self.cells[src * width + c].clone();
            }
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

#[derive(Clone)]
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

const INLINE: usize = 22;

#[derive(Clone)]
enum CellText {
    Inline(u8, [u8; INLINE]),
    Heap(Box<str>),
}

const _: () = assert!(size_of::<CellText>() == 24);

impl CellText {
    const SPACE: CellText = {
        let mut bytes = [0; INLINE];
        bytes[0] = b' ';
        CellText::Inline(1, bytes)
    };

    fn new(text: &str) -> CellText {
        if text.len() > INLINE {
            return CellText::Heap(text.into());
        }
        let mut bytes = [0; INLINE];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        CellText::Inline(text.len() as u8, bytes)
    }

    fn as_str(&self) -> &str {
        match self {
            CellText::Inline(len, bytes) => {
                str::from_utf8(&bytes[..usize::from(*len)]).expect("Inline holds a whole str")
            }
            CellText::Heap(text) => text,
        }
    }
}
