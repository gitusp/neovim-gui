//! The image notifications and the text of image cells (spec.md 「画像 (R10)」).

use std::str::Chars;

use crate::rpc::Message;

/// What a plugin asks of the GUI with neovim_gui_image_load or neovim_gui_image_unload (spec.md
/// 「読み込み」).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notification {
    Load { id: u16, path: String },
    Unload { id: u16 },
}

/// What an image cell's text says: the image `id`, the cell's `row` and `col` in the placement,
/// and the placement's width `cols` in columns (spec.md 「画像の印」).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub id: u16,
    pub row: u16,
    pub col: u16,
    pub cols: u16,
}

const BASE: u16 = 112;
const FIRST_MARK: u32 = 0x300;
const MAX_ID: u16 = BASE * BASE - 1;

/// The load or unload that `msg` asks for, or None for any other message and for a notification
/// whose id is not an integer from 0 to 12543 or whose path is not a string. Later arguments are
/// not read, and the path need not be absolute (spec.md 「読み込み」).
pub fn notification(msg: &Message<'_>) -> Option<Notification> {
    let Message::Notification { method, params } = msg else {
        return None;
    };
    let mut params = params.items()?;
    let mut id = || params.next()?.as_int().filter(|&id| id <= MAX_ID);
    match &**method {
        "neovim_gui_image_load" => {
            let id = id()?;
            let path = params.next()?.as_str()?.into_owned();
            Some(Notification::Load { id, path })
        }
        "neovim_gui_image_unload" => Some(Notification::Unload { id: id()? }),
        _ => None,
    }
}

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

fn number(marks: &mut Chars<'_>) -> Option<u16> {
    let mut digit = || {
        let d = u32::from(marks.next()?).checked_sub(FIRST_MARK)?;
        u16::try_from(d).ok().filter(|&d| d < BASE)
    };
    Some(digit()? * BASE + digit()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{Decoder, Value, encode_value};

    fn read(message: Value) -> Option<Notification> {
        let mut decoder = Decoder::new();
        decoder.push(&encode_value(&message));
        let msg = decoder.messages().next().expect("one message");
        notification(&msg)
    }

    #[test]
    fn only_a_notification_loads() {
        let s = |text: &str| Value::Str(text.to_owned());
        let params = Value::Array(vec![Value::Int(3), s("/a.png")]);
        let load = Value::Array(vec![
            Value::Int(2),
            s("neovim_gui_image_load"),
            params.clone(),
        ]);
        let request = Value::Array(vec![
            Value::Int(0),
            Value::Int(1),
            s("neovim_gui_image_load"),
            params,
        ]);
        let path = "/a.png".to_owned();
        assert_eq!(read(load), Some(Notification::Load { id: 3, path }));
        assert_eq!(read(request), None);
    }
}
