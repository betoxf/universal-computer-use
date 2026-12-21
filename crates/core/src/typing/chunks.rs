//! Splits typed text into chunks of at most 32 UTF-16 code units.

pub(crate) const MAX_CHUNK_UTF16: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chunk {
    pub(crate) text: String,
    pub(crate) utf16_len: usize,
}

/// Splits text into chunks of at most [`MAX_CHUNK_UTF16`] UTF-16 code units.
/// A typed unit stays whole; an oversized cluster is cut at scalar boundaries.
pub(crate) fn chunks(text: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_utf16 = 0;
    for unit in keystroke_units(text) {
        for piece in split_unit(&unit) {
            let piece_utf16 = utf16_len(&piece);
            if current_utf16 > 0 && current_utf16 + piece_utf16 > MAX_CHUNK_UTF16 {
                chunks.push(Chunk {
                    text: std::mem::take(&mut current),
                    utf16_len: current_utf16,
                });
                current_utf16 = 0;
            }
            current.push_str(&piece);
            current_utf16 += piece_utf16;
        }
    }
    if !current.is_empty() {
        chunks.push(Chunk {
            text: current,
            utf16_len: current_utf16,
        });
    }
    chunks
}

fn split_unit(unit: &str) -> Vec<String> {
    if utf16_len(unit) <= MAX_CHUNK_UTF16 {
        return vec![unit.to_owned()];
    }
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut current_utf16 = 0;
    for character in unit.chars() {
        let character_utf16 = character.len_utf16();
        if current_utf16 > 0 && current_utf16 + character_utf16 > MAX_CHUNK_UTF16 {
            pieces.push(std::mem::take(&mut current));
            current_utf16 = 0;
        }
        current.push(character);
        current_utf16 += character_utf16;
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// Splits text into the units one keystroke produces: a character with the
/// combining marks, variation selectors, emoji modifiers and joined characters
/// that render with it, and CR LF as one unit.
pub(crate) fn keystroke_units(text: &str) -> Vec<String> {
    let mut units: Vec<String> = Vec::new();
    let mut joining = false;
    for character in text.chars() {
        let attaches = joining
            || extends_previous(character)
            || (character == '\n' && units.last().is_some_and(|unit| unit == "\r"));
        match units.last_mut() {
            Some(unit) if attaches => unit.push(character),
            _ => units.push(character.to_string()),
        }
        joining = character == '\u{200D}';
    }
    units
}

fn extends_previous(character: char) -> bool {
    matches!(
        u32::from(character),
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x200D
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
    )
}

pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub(crate) fn prefix_by_utf16(text: &str, units: usize) -> Option<&str> {
    let mut seen = 0;
    for (index, character) in text.char_indices() {
        if seen == units {
            return Some(&text[..index]);
        }
        seen += character.len_utf16();
        if seen > units {
            return None;
        }
    }
    (seen == units).then_some(text)
}

pub(crate) fn suffix_from_utf16(text: &str, units: usize) -> Option<&str> {
    prefix_by_utf16(text, units).map(|prefix| &text[prefix.len()..])
}

#[cfg(test)]
#[path = "chunks_tests.rs"]
mod tests;
