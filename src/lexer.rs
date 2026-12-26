//! Lexer for Protocol Buffers (proto2, proto3, and editions).

use crate::span::ByteSpan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Ident,
    IntLit,
    FloatLit,
    StringLit,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LAngle,
    RAngle,
    Eq,
    Semi,
    Comma,
    Dot,
    Colon,
    Minus,
    Plus,
    Slash,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: ByteSpan,
}

impl Token {
    pub fn text<'a>(self, src: &'a str) -> &'a str {
        &src[self.span.start..self.span.end]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    Line,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comment {
    pub kind: CommentKind,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexError {
    pub span: ByteSpan,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct LexResult {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
    pub errors: Vec<LexError>,
}

pub fn lex(src: &str) -> LexResult {
    let mut out = LexResult::default();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    // Skip UTF-8 BOM if present.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment: // ...
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            let end = if i > start && bytes[i - 1] == b'\r' { i - 1 } else { i };
            out.comments.push(Comment { kind: CommentKind::Line, span: ByteSpan::new(start, end) });
            continue;
        }

        // Block comment: /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = len;
                out.errors.push(LexError {
                    span: ByteSpan::new(start, len),
                    message: "Unterminated block comment".into(),
                });
            }
            out.comments.push(Comment { kind: CommentKind::Block, span: ByteSpan::new(start, i) });
            continue;
        }

        // String literal: "..." or '...'
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            if !closed {
                out.errors.push(LexError {
                    span: ByteSpan::new(start, i),
                    message: "Unterminated string literal".into(),
                });
            }
            out.tokens.push(Token { kind: TokenKind::StringLit, span: ByteSpan::new(start, i) });
            continue;
        }

        // Identifier
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            out.tokens.push(Token { kind: TokenKind::Ident, span: ByteSpan::new(start, i) });
            continue;
        }

        // Numeric literal (int, hex, octal, float, leading-dot float)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            let mut is_float = false;
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X') {
                i += 2;
                let hex_start = i;
                while i < len && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if i == hex_start {
                    out.errors.push(LexError {
                        span: ByteSpan::new(start, i),
                        message: "Invalid hexadecimal literal".into(),
                    });
                }
            } else {
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i < len && bytes[i] == b'.' {
                    is_float = true;
                    i += 1;
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'e' | b'E') {
                    is_float = true;
                    i += 1;
                    if i < len && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    let exp_start = i;
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == exp_start {
                        out.errors.push(LexError {
                            span: ByteSpan::new(start, i),
                            message: "Invalid exponent in numeric literal".into(),
                        });
                    }
                }
            }
            let kind = if is_float { TokenKind::FloatLit } else { TokenKind::IntLit };
            out.tokens.push(Token { kind, span: ByteSpan::new(start, i) });
            continue;
        }

        // Single-character punctuation
        let kind = match b {
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b'<' => TokenKind::LAngle,
            b'>' => TokenKind::RAngle,
            b'=' => TokenKind::Eq,
            b';' => TokenKind::Semi,
            b',' => TokenKind::Comma,
            b'.' => TokenKind::Dot,
            b':' => TokenKind::Colon,
            b'-' => TokenKind::Minus,
            b'+' => TokenKind::Plus,
            b'/' => TokenKind::Slash,
            _ => {
                let start = i;
                let ch_len = src[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
                out.tokens.push(Token { kind: TokenKind::Unknown, span: ByteSpan::new(start, i) });
                out.errors.push(LexError {
                    span: ByteSpan::new(start, i),
                    message: format!("Unexpected character `{}`", &src[start..i]),
                });
                continue;
            }
        };
        out.tokens.push(Token { kind, span: ByteSpan::new(i, i + 1) });
        i += 1;
    }

    out
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Unquotes a protobuf string literal (`"..."` or `'...'`).
pub fn unquote_string(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let inner = if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        &raw[1..raw.len() - 1]
    } else if !bytes.is_empty() && (bytes[0] == b'"' || bytes[0] == b'\'') {
        &raw[1..]
    } else {
        raw
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Returns the byte span inside the quotes of a string literal, if valid.
pub fn string_inner_span(raw: &str, span: ByteSpan) -> ByteSpan {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        ByteSpan::new(span.start + 1, span.end - 1)
    } else {
        span
    }
}

/// Parses a protobuf integer literal (decimal, `0x` hex, or leading-`0` octal).
pub fn parse_int_literal(raw: &str, negative: bool) -> Option<i64> {
    let value = if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()?
    } else if raw.len() > 1 && raw.starts_with('0') && raw.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        i64::from_str_radix(&raw[1..], 8).ok()?
    } else {
        raw.parse::<i64>().ok()?
    };
    if negative { value.checked_neg() } else { Some(value) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_comments_strings_and_numbers() {
        let src = "/* multi\nline */ syntax = \"proto3\"; // tail\nint32 a = 0x10; double f = .5e2;";
        let res = lex(src);
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.comments.len(), 2);
        assert_eq!(res.comments[0].kind, CommentKind::Block);
        assert_eq!(res.comments[1].kind, CommentKind::Line);
        assert_eq!(parse_int_literal("0x10", false), Some(16));
        assert_eq!(parse_int_literal("010", false), Some(8));
        assert_eq!(parse_int_literal("42", true), Some(-42));
    }

    #[test]
    fn reports_unterminated_block_comment() {
        let res = lex("message A { /* oops");
        assert_eq!(res.errors.len(), 1);
    }
}
