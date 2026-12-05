//! The text of image cells (spec.md 「画像 (R10)」).

use std::str::Chars;

/// What an image cell's text says: the image `id`, the cell's `row` and `col` in the placement,
/// and the placement's width `cols` in columns (spec.md 「画像の印」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub id: u16,
    pub row: u16,
    pub col: u16,
    pub cols: u16,
}

/// Each number is two digits in base 112, and U+0300 + d is the digit d.
const BASE: u16 = 112;
const ZERO: u32 = 0x300;

/// The piece that `text` names: a space and 8 combining marks, with `col` less than `cols`. Any
/// other text names none (spec.md 「画像の印」).
pub fn piece(text: &str) -> Option<Piece> {
    let mut marks = text.strip_prefix(' ')?.chars();
    let mut next = || number(&mut marks);
    let piece = Piece {
        id: next()?,
        row: next()?,
        col: next()?,
        cols: next()?,
    };
    (marks.next().is_none() && piece.col < piece.cols).then_some(piece)
}

/// The next two marks as one number, the high digit first.
fn number(marks: &mut Chars<'_>) -> Option<u16> {
    let mut digit = || {
        let d = u32::from(marks.next()?).checked_sub(ZERO)?;
        u16::try_from(d).ok().filter(|&d| d < BASE)
    };
    Some(digit()? * BASE + digit()?)
}
