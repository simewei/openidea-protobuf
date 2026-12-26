//! Source byte spans and fast UTF-16 position/range conversion.

use openidea_plugin::{Position, Range};

/// Half-open UTF-8 byte interval `[start, end)` within a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

impl ByteSpan {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn is_empty(self) -> bool {
        self.start >= self.end
    }

    /// True when `offset` sits inside or directly at the right boundary (caret after a word).
    pub const fn contains_inclusive(self, offset: usize) -> bool {
        self.start <= offset && offset <= self.end
    }

    pub const fn merge(self, other: Self) -> Self {
        let start = if self.start < other.start { self.start } else { other.start };
        let end = if self.end > other.end { self.end } else { other.end };
        Self { start, end }
    }
}

/// Precomputed line start byte offsets for O(log N) UTF-16 coordinate conversion.
#[derive(Clone, Debug)]
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self { line_starts }
    }

    pub fn position(&self, text: &str, byte_offset: usize) -> Position {
        let clamped = clamp_char_boundary(text, byte_offset.min(text.len()));
        let line_idx = self.line_starts.partition_point(|&start| start <= clamped).saturating_sub(1);
        let line_start = self.line_starts[line_idx];
        let col: u32 = text[line_start..clamped].chars().map(|ch| ch.len_utf16() as u32).sum();
        Position::new(line_idx as u32, col)
    }

    pub fn range(&self, text: &str, span: ByteSpan) -> Range {
        Range::new(self.position(text, span.start), self.position(text, span.end))
    }

    /// Splits a potentially multi-line span into non-empty single-line UTF-16 ranges.
    pub fn single_line_ranges(&self, text: &str, span: ByteSpan) -> Vec<Range> {
        let start = clamp_char_boundary(text, span.start.min(text.len()));
        let end = clamp_char_boundary(text, span.end.min(text.len()));
        if start >= end {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cursor = start;
        while cursor < end {
            let slice = &text[cursor..end];
            let seg_len = slice.find('\n').unwrap_or(slice.len());
            let mut seg_end = cursor + seg_len;
            if seg_end > cursor && text.as_bytes()[seg_end - 1] == b'\r' {
                seg_end -= 1;
            }
            if seg_end > cursor {
                out.push(self.range(text, ByteSpan::new(cursor, seg_end)));
            }
            if seg_len == slice.len() {
                break;
            }
            cursor += seg_len + 1;
        }
        out
    }

    /// Converts a 0-based UTF-16 editor position back to a UTF-8 byte offset.
    pub fn offset(&self, text: &str, pos: Position) -> Option<usize> {
        let line = pos.line as usize;
        let &line_start = self.line_starts.get(line)?;
        let line_end = self
            .line_starts
            .get(line + 1)
            .map(|&next| next.saturating_sub(1))
            .unwrap_or(text.len());
        let line_end = if line_end > line_start && text.as_bytes()[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let mut units = 0u32;
        for (rel, ch) in text[line_start..line_end].char_indices() {
            if units >= pos.character {
                return Some(line_start + rel);
            }
            units += ch.len_utf16() as u32;
        }
        Some(line_end)
    }
}

fn clamp_char_boundary(text: &str, mut offset: usize) -> usize {
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_utf16_and_splits_multiline_spans() {
        let text = "ab\r\n/* 你好\n😀 */\nend";
        let idx = LineIndex::new(text);
        let pos = idx.position(text, text.find("*/").unwrap());
        assert_eq!(pos, Position::new(2, 3));
        assert_eq!(idx.offset(text, pos), text.find("*/"));

        let comment_start = text.find("/*").unwrap();
        let comment_end = text.find("*/").unwrap() + 2;
        let parts = idx.single_line_ranges(text, ByteSpan::new(comment_start, comment_end));
        assert_eq!(
            parts,
            vec![
                Range::new(Position::new(1, 0), Position::new(1, 5)),
                Range::new(Position::new(2, 0), Position::new(2, 5)),
            ]
        );
    }
}
