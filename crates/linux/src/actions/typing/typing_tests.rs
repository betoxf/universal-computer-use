use super::*;

#[test]
fn blind_chunking_splits_at_char_boundaries_without_dropping_tail() {
    let text = format!("{}{}", "a".repeat(BLIND_CHUNK_CHARS), "😀b");
    let chunks = char_chunks(&text, BLIND_CHUNK_CHARS);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks.concat(), text);
}

#[test]
fn blind_chunking_keeps_crlf_pairs_atomic_across_boundaries() {
    let text = format!("{}\r\ntail", "a".repeat(BLIND_CHUNK_CHARS - 1));
    let chunks = char_chunks(&text, BLIND_CHUNK_CHARS);
    assert!(
        chunks.iter().all(|chunk| !chunk.ends_with('\r')),
        "a CR LF pair must never be split across blind chunks: {chunks:?}"
    );
    assert_eq!(chunks.concat(), text);
}
