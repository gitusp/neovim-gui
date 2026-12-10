//! The document the GUI shows the IME: the line nvim edits through the IME, with the preedit at
//! the cursor (spec.md 「IME に見せる文書」).

/// A span in UTF-16 units, like NSRange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub location: usize,
    pub length: usize,
}

/// The line split at the cursor, and the preedit with its cursor in UTF-16 units.
pub struct Document<'a> {
    text: Option<(&'a str, &'a str)>,
    preedit: Option<(&'a str, usize)>,
}

impl<'a> Document<'a> {
    /// `text` is Ui::text. A preedit cursor past the preedit counts as its end.
    pub fn new(
        text: Option<(&'a str, &'a str)>,
        preedit: Option<(&'a str, usize)>,
    ) -> Document<'a> {
        let preedit = preedit.map(|(p, k)| (p, k.min(utf16_len(p))));
        Document { text, preedit }
    }

    /// selectedRange: the caret, inside the preedit when there is one.
    pub fn selected_range(&self) -> Option<Range> {
        self.text?;
        let k = self.preedit.map_or(0, |(_, k)| k);
        Some(Range {
            location: self.cursor() + k,
            length: 0,
        })
    }

    /// markedRange: the preedit, at 0 when there is no document.
    pub fn marked_range(&self) -> Option<Range> {
        let (p, _) = self.preedit?;
        Some(Range {
            location: self.cursor(),
            length: utf16_len(p),
        })
    }

    /// attributedSubstringForProposedRange: the text of `proposed` clamped to the document and
    /// widened to whole characters, and the range it covers (spec.md 「NSTextInputClient」).
    pub fn substring(&self, proposed: Range) -> Option<(String, Range)> {
        let (before, after) = self.text?;
        let preedit = self.preedit.map_or("", |(p, _)| p);
        let units: Vec<u16> = [before, preedit, after]
            .iter()
            .flat_map(|s| s.encode_utf16())
            .collect();
        let len = units.len();
        let start = proposed.location.min(len);
        let end = proposed
            .location
            .checked_add(proposed.length)
            .map_or(len, |end| end.min(len));
        if start == end {
            return None;
        }
        let splits_pair = |i: usize| units.get(i).is_some_and(|u| (0xDC00..0xE000).contains(u));
        let start = start - usize::from(splits_pair(start));
        let end = end + usize::from(splits_pair(end));
        let range = Range {
            location: start,
            length: end - start,
        };
        Some((String::from_utf16_lossy(&units[start..end]), range))
    }

    fn cursor(&self) -> usize {
        self.text.map_or(0, |(before, _)| utf16_len(before))
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}
