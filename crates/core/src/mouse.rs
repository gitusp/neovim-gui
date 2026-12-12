//! What the GUI sends for the mouse, and where (spec.md 「マウス」). Only the last frame and the
//! events decide it, so the golden tests check it without AppKit.

use crate::scale::{Layout, Role};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
}

/// One `nvim_input_mouse` call (spec.md 「core の公開 API」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Press(Button),
    Drag(Button),
    Release(Button),
    Wheel(Wheel),
    Move,
}

/// The cell under the pointer at `x` and `y`, the pixels from cell (0, 0)'s top left, in the last
/// frame: its runs, its `(cols, rows)`, and its cell's width and height in pixels (spec.md 「位置」).
/// A point off the grid takes the nearest cell. A cell of a run takes the char drawn under the
/// pointer. A reserved row holds no other run's cells, so only one run holds the cell.
pub fn cell(layout: &Layout, size: (u16, u16), cell: (u32, u32), x: i64, y: i64) -> (u16, u16) {
    let (width, height) = (i64::from(cell.0), i64::from(cell.1));
    let last = |count: u16, side: i64| (i64::from(count) * side - 1).max(0);
    let x = x.clamp(0, last(size.0, width));
    let y = y.clamp(0, last(size.1, height));
    let (row, col) = ((y / height) as u16, (x / width) as u16);
    if layout.role(row, col) != Role::Run {
        return (row, col);
    }
    let run = layout.runs.iter().find(|run| {
        (run.col..run.end).contains(&col) && (run.row == row || run.reserved && run.row == row + 1)
    });
    let Some(run) = run else {
        return (row, col);
    };
    let from_left = x - i64::from(run.col) * width;
    let char = run
        .chars
        .iter()
        .find(|c| (i64::from(c.left)..i64::from(c.right)).contains(&from_left));
    (run.row, char.map_or(col, |c| c.col))
}

/// Decides which button and move events go to nvim (spec.md 「ボタン」, 「ポインタの移動」).
#[derive(Debug, Default)]
pub struct Pointer {
    /// Whether each button's Press went out with no Release since, indexed by `Button`.
    pressed: [bool; 5],
    /// The cell of the last event that this sent.
    last: Option<(u16, u16)>,
}

impl Pointer {
    pub fn new() -> Pointer {
        Pointer::default()
    }

    /// A Press of a held button means its Release never came, so the button is forgotten first.
    /// The new Press goes only while nvim says `mouse_on`.
    pub fn press(&mut self, button: Button, cell: (u16, u16), mouse: bool) -> Option<Event> {
        self.pressed[button as usize] = mouse;
        mouse.then(|| self.sent(Event::Press(button), cell))
    }

    pub fn drag(&mut self, button: Button, cell: (u16, u16)) -> Option<Event> {
        let send = self.pressed[button as usize] && self.last != Some(cell);
        send.then(|| self.sent(Event::Drag(button), cell))
    }

    /// Goes for a held button even after `mouse_off`, since nvim always takes a held button's
    /// release.
    pub fn release(&mut self, button: Button, cell: (u16, u16)) -> Option<Event> {
        let held = std::mem::take(&mut self.pressed[button as usize]);
        held.then(|| self.sent(Event::Release(button), cell))
    }

    pub fn moved(&mut self, cell: (u16, u16), mouse: bool, mousemoveevent: bool) -> Option<Event> {
        let send =
            mouse && mousemoveevent && !self.pressed.contains(&true) && self.last != Some(cell);
        send.then(|| self.sent(Event::Move, cell))
    }

    fn sent(&mut self, event: Event, cell: (u16, u16)) -> Event {
        self.last = Some(cell);
        event
    }
}

/// Turns the amounts of `scrollWheel:` into wheel events (spec.md 「ホイール」).
#[derive(Debug, Default)]
pub struct Scroll {
    /// The trackpad's amount on each axis, in cells, that no event has sent yet.
    x: f64,
    y: f64,
}

impl Scroll {
    pub fn new() -> Scroll {
        Scroll::default()
    }

    /// Uses only the axis with the larger amount, the vertical one on a tie, and leaves the other
    /// axis's sum as it was. A wheel's amount, in lines, never touches the sums.
    pub fn wheel(&mut self, dx: f64, dy: f64, precise: bool, began: bool) -> Option<(Wheel, u32)> {
        if began {
            (self.x, self.y) = (0.0, 0.0);
        }
        let (amount, sum, wheel) = if dy.abs() >= dx.abs() {
            let wheel = if dy > 0.0 { Wheel::Up } else { Wheel::Down };
            (dy, &mut self.y, wheel)
        } else {
            let wheel = if dx > 0.0 { Wheel::Left } else { Wheel::Right };
            (dx, &mut self.x, wheel)
        };
        if amount == 0.0 {
            return None;
        }
        if !precise {
            return Some((wheel, (amount.abs().round() as u32).max(1)));
        }
        if *sum * amount < 0.0 {
            *sum = 0.0;
        }
        *sum += amount;
        let count = sum.abs().trunc();
        *sum -= count.copysign(amount);
        (count >= 1.0).then_some((wheel, count as u32))
    }
}
