use super::*;

fn joined(chunks: &[Chunk]) -> String {
    chunks.iter().map(|chunk| chunk.text.as_str()).collect()
}

#[test]
fn no_chunk_exceeds_the_utf16_cap() {
    let text = "a漢😀e\u{0301}\r\n".repeat(20);
    let chunks = chunks(&text);

    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.utf16_len <= MAX_CHUNK_UTF16)
    );
    assert!(
        chunks
            .iter()
            .all(|chunk| utf16_len(&chunk.text) == chunk.utf16_len)
    );
    assert_eq!(joined(&chunks), text);
}

#[test]
fn an_oversized_joined_cluster_is_cut_at_scalar_boundaries() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let text = [family; 6].join("\u{200D}");
    let chunks = chunks(&text);

    assert!(chunks.len() > 1);
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.utf16_len <= MAX_CHUNK_UTF16)
    );
    assert_eq!(joined(&chunks), text);
}

#[test]
fn surrogates_combining_marks_and_crlf_stay_whole() {
    let text = format!("{}😀e\u{0301}\r\nz", "a".repeat(30));
    let chunks = chunks(&text);

    assert_eq!(joined(&chunks), text);
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk.utf16_len <= MAX_CHUNK_UTF16)
    );
    assert!(chunks.iter().all(|chunk| !chunk.text.ends_with('\u{200D}')));
}

#[test]
fn utf16_prefix_and_suffix_follow_code_units() {
    let text = "a😀b";

    assert_eq!(prefix_by_utf16(text, 0), Some(""));
    assert_eq!(prefix_by_utf16(text, 1), Some("a"));
    assert_eq!(prefix_by_utf16(text, 3), Some("a😀"));
    assert_eq!(prefix_by_utf16(text, 4), Some(text));
    assert_eq!(prefix_by_utf16(text, 2), None);
    assert_eq!(suffix_from_utf16(text, 3), Some("b"));
}

#[test]
fn keystroke_units_keep_crlf_and_joined_emoji_together() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    assert_eq!(
        keystroke_units(&format!("a\r\n{family}b")),
        ["a", "\r\n", family, "b"]
    );
}
