//! Fault-tolerant recursive-descent parser for Protocol Buffers (proto2, proto3, editions).

use crate::lexer::{self, Comment, Token, TokenKind};
use crate::span::ByteSpan;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentPart {
    pub name: String,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StringPart {
    pub value: String,
    pub span: ByteSpan,
    pub inner_span: ByteSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntaxVersion {
    Proto2,
    Proto3,
    Edition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxDecl {
    pub keyword_span: ByteSpan,
    pub version: SyntaxVersion,
    pub raw_value: String,
    pub value_span: ByteSpan,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDecl {
    pub keyword_span: ByteSpan,
    pub parts: Vec<IdentPart>,
    pub span: ByteSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportModifier {
    Public,
    Weak,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportDecl {
    pub keyword_span: ByteSpan,
    pub modifier: Option<(ImportModifier, ByteSpan)>,
    pub path: StringPart,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeRef {
    pub leading_dot: bool,
    pub parts: Vec<IdentPart>,
    pub span: ByteSpan,
}

impl TypeRef {
    pub fn full_name(&self) -> String {
        let joined = self.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(".");
        if self.leading_dot { format!(".{joined}") } else { joined }
    }

    pub fn is_scalar(&self) -> bool {
        !self.leading_dot && self.parts.len() == 1 && is_scalar_type(&self.parts[0].name)
    }

    pub fn is_valid_map_key(&self) -> bool {
        !self.leading_dot && self.parts.len() == 1 && is_valid_map_key_type(&self.parts[0].name)
    }

    pub fn last_part(&self) -> Option<&IdentPart> {
        self.parts.last()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionNamePart {
    Ident(IdentPart),
    Extension(TypeRef),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionName {
    pub parts: Vec<OptionNamePart>,
    pub span: ByteSpan,
}

impl OptionName {
    pub fn simple_name(&self) -> Option<&str> {
        if self.parts.len() == 1
            && let OptionNamePart::Ident(ident) = &self.parts[0]
        {
            return Some(ident.name.as_str());
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    Bool(bool, ByteSpan),
    Int(i64, ByteSpan),
    Float(ByteSpan),
    String(StringPart),
    Ident(IdentPart),
    Aggregate(ByteSpan),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionDecl {
    pub keyword_span: Option<ByteSpan>,
    pub name: OptionName,
    pub value: Option<OptionValue>,
    pub span: ByteSpan,
}

impl OptionDecl {
    pub fn is_true_flag(&self, flag_name: &str) -> bool {
        self.name.simple_name() == Some(flag_name) && matches!(self.value, Some(OptionValue::Bool(true, _)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldLabel {
    Optional,
    Required,
    Repeated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Normal {
        ty: TypeRef,
    },
    Map {
        map_kw_span: ByteSpan,
        key_type: TypeRef,
        value_type: TypeRef,
    },
    Group {
        group_kw_span: ByteSpan,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDecl {
    pub label: Option<(FieldLabel, ByteSpan)>,
    pub kind: FieldKind,
    pub name: IdentPart,
    pub number: Option<i64>,
    pub number_span: Option<ByteSpan>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl FieldDecl {
    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OneofDecl {
    pub keyword_span: ByteSpan,
    pub name: IdentPart,
    pub fields: Vec<FieldDecl>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberRange {
    pub start: i64,
    pub end: Option<i64>,
    pub to_max: bool,
    pub to_kw_span: Option<ByteSpan>,
    pub max_kw_span: Option<ByteSpan>,
    pub span: ByteSpan,
}

impl NumberRange {
    pub fn contains(&self, num: i64) -> bool {
        if self.to_max {
            num >= self.start
        } else if let Some(end) = self.end {
            num >= self.start && num <= end
        } else {
            num == self.start
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedDecl {
    pub keyword_span: ByteSpan,
    pub ranges: Vec<NumberRange>,
    pub names: Vec<StringPart>,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionsDecl {
    pub keyword_span: ByteSpan,
    pub ranges: Vec<NumberRange>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageDecl {
    pub keyword_span: ByteSpan,
    pub name: IdentPart,
    pub fields: Vec<FieldDecl>,
    pub oneofs: Vec<OneofDecl>,
    pub messages: Vec<MessageDecl>,
    pub enums: Vec<EnumDecl>,
    pub extends: Vec<ExtendDecl>,
    pub reserved: Vec<ReservedDecl>,
    pub extensions: Vec<ExtensionsDecl>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl MessageDecl {
    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumValueDecl {
    pub name: IdentPart,
    pub number: Option<i64>,
    pub number_span: Option<ByteSpan>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl EnumValueDecl {
    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumDecl {
    pub keyword_span: ByteSpan,
    pub name: IdentPart,
    pub values: Vec<EnumValueDecl>,
    pub reserved: Vec<ReservedDecl>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl EnumDecl {
    pub fn allow_alias(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("allow_alias"))
    }

    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcDecl {
    pub keyword_span: ByteSpan,
    pub name: IdentPart,
    pub req_stream: Option<ByteSpan>,
    pub req_type: Option<TypeRef>,
    pub returns_kw_span: Option<ByteSpan>,
    pub resp_stream: Option<ByteSpan>,
    pub resp_type: Option<TypeRef>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl RpcDecl {
    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceDecl {
    pub keyword_span: ByteSpan,
    pub name: IdentPart,
    pub rpcs: Vec<RpcDecl>,
    pub options: Vec<OptionDecl>,
    pub span: ByteSpan,
}

impl ServiceDecl {
    pub fn is_deprecated(&self) -> bool {
        self.options.iter().any(|o| o.is_true_flag("deprecated"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtendDecl {
    pub keyword_span: ByteSpan,
    pub target: TypeRef,
    pub fields: Vec<FieldDecl>,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub span: ByteSpan,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct ProtoFile {
    pub syntax: Option<SyntaxDecl>,
    pub package: Option<PackageDecl>,
    pub imports: Vec<ImportDecl>,
    pub options: Vec<OptionDecl>,
    pub messages: Vec<MessageDecl>,
    pub enums: Vec<EnumDecl>,
    pub services: Vec<ServiceDecl>,
    pub extends: Vec<ExtendDecl>,
    pub comments: Vec<Comment>,
    pub errors: Vec<ParseError>,
}

impl ProtoFile {
    pub fn effective_syntax(&self) -> SyntaxVersion {
        self.syntax.as_ref().map_or(SyntaxVersion::Proto2, |s| s.version)
    }
}

pub fn is_scalar_type(name: &str) -> bool {
    matches!(
        name,
        "double"
            | "float"
            | "int32"
            | "int64"
            | "uint32"
            | "uint64"
            | "sint32"
            | "sint64"
            | "fixed32"
            | "fixed64"
            | "sfixed32"
            | "sfixed64"
            | "bool"
            | "string"
            | "bytes"
    )
}

pub fn is_valid_map_key_type(name: &str) -> bool {
    matches!(
        name,
        "int32"
            | "int64"
            | "uint32"
            | "uint64"
            | "sint32"
            | "sint64"
            | "fixed32"
            | "fixed64"
            | "sfixed32"
            | "sfixed64"
            | "bool"
            | "string"
    )
}

pub fn parse(src: &str) -> ProtoFile {
    let lexed = lexer::lex(src);
    let mut errors: Vec<ParseError> = lexed
        .errors
        .into_iter()
        .map(|e| ParseError { span: e.span, message: e.message })
        .collect();

    let mut p = Parser { src, tokens: lexed.tokens, pos: 0, errors: Vec::new() };
    let mut file = ProtoFile {
        syntax: None,
        package: None,
        imports: Vec::new(),
        options: Vec::new(),
        messages: Vec::new(),
        enums: Vec::new(),
        services: Vec::new(),
        extends: Vec::new(),
        comments: lexed.comments,
        errors: Vec::new(),
    };

    while !p.at_eof() {
        if p.eat(TokenKind::Semi).is_some() {
            continue;
        }
        if p.at_ident("syntax") || p.at_ident("edition") {
            if let Some(decl) = p.parse_syntax() {
                file.syntax = Some(decl);
            }
        } else if p.at_ident("package") {
            if let Some(decl) = p.parse_package() {
                file.package = Some(decl);
            }
        } else if p.at_ident("import") {
            if let Some(decl) = p.parse_import() {
                file.imports.push(decl);
            }
        } else if p.at_ident("option") {
            if let Some(decl) = p.parse_option_stmt() {
                file.options.push(decl);
            }
        } else if p.at_ident("message") {
            if let Some(decl) = p.parse_message() {
                file.messages.push(decl);
            }
        } else if p.at_ident("enum") {
            if let Some(decl) = p.parse_enum() {
                file.enums.push(decl);
            }
        } else if p.at_ident("service") {
            if let Some(decl) = p.parse_service() {
                file.services.push(decl);
            }
        } else if p.at_ident("extend") {
            if let Some(decl) = p.parse_extend() {
                file.extends.push(decl);
            }
        } else {
            let tok = p.peek().unwrap();
            p.error(tok.span, format!("Unexpected token `{}` at top level", tok.text(p.src)));
            p.sync_to_stmt_end(false);
        }
    }

    errors.extend(p.errors);
    file.errors = errors;
    file
}

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    errors: Vec<ParseError>,
}

impl<'a> Parser<'a> {
    fn at_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn peek_n(&self, offset: usize) -> Option<Token> {
        self.tokens.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<Token> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek().is_some_and(|t| t.kind == kind)
    }

    fn at_ident(&self, word: &str) -> bool {
        self.peek().is_some_and(|t| t.kind == TokenKind::Ident && t.text(self.src) == word)
    }

    fn eat(&mut self, kind: TokenKind) -> Option<Token> {
        if self.at(kind) { self.bump() } else { None }
    }

    fn eat_ident(&mut self, word: &str) -> Option<Token> {
        if self.at_ident(word) { self.bump() } else { None }
    }

    fn current_span(&self) -> ByteSpan {
        if let Some(t) = self.peek() {
            t.span
        } else if let Some(last) = self.tokens.last() {
            ByteSpan::new(last.span.end, last.span.end)
        } else {
            ByteSpan::new(0, 0)
        }
    }

    fn error(&mut self, span: ByteSpan, message: impl Into<String>) {
        self.errors.push(ParseError { span, message: message.into() });
    }

    fn expect(&mut self, kind: TokenKind, expected: &str) -> Option<Token> {
        if let Some(tok) = self.eat(kind) {
            Some(tok)
        } else {
            self.error(self.current_span(), format!("Expected {expected}"));
            None
        }
    }

    fn expect_ident(&mut self, expected: &str) -> Option<IdentPart> {
        if let Some(tok) = self.eat(TokenKind::Ident) {
            Some(IdentPart { name: tok.text(self.src).to_owned(), span: tok.span })
        } else {
            self.error(self.current_span(), format!("Expected {expected}"));
            None
        }
    }

    /// Parses one or more adjacent string literals (protobuf concatenates adjacent strings).
    fn parse_string_part(&mut self) -> Option<StringPart> {
        let first = self.eat(TokenKind::StringLit)?;
        let raw = first.text(self.src);
        let mut value = lexer::unquote_string(raw);
        let mut span = first.span;
        let mut inner_span = lexer::string_inner_span(raw, first.span);
        while let Some(next) = self.eat(TokenKind::StringLit) {
            let next_raw = next.text(self.src);
            value.push_str(&lexer::unquote_string(next_raw));
            span = span.merge(next.span);
            inner_span = inner_span.merge(lexer::string_inner_span(next_raw, next.span));
        }
        Some(StringPart { value, span, inner_span })
    }

    fn sync_to_stmt_end(&mut self, stop_at_rbrace: bool) {
        let mut brace_depth = 0u32;
        while let Some(tok) = self.peek() {
            match tok.kind {
                TokenKind::LBrace => {
                    brace_depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    if brace_depth == 0 {
                        if !stop_at_rbrace {
                            self.bump();
                        }
                        break;
                    }
                    brace_depth -= 1;
                    self.bump();
                    if brace_depth == 0 {
                        break;
                    }
                }
                TokenKind::Semi if brace_depth == 0 => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn parse_syntax(&mut self) -> Option<SyntaxDecl> {
        let kw = self.bump()?;
        let is_edition = kw.text(self.src) == "edition";
        self.expect(TokenKind::Eq, "`=`");
        let Some(val) = self.parse_string_part() else {
            self.error(self.current_span(), "Expected syntax version string");
            self.sync_to_stmt_end(false);
            return None;
        };
        let semi = self.expect(TokenKind::Semi, "`;`");
        let version = if is_edition {
            SyntaxVersion::Edition
        } else if val.value == "proto3" {
            SyntaxVersion::Proto3
        } else if val.value == "proto2" {
            SyntaxVersion::Proto2
        } else {
            self.error(val.span, format!("Unsupported syntax `{}`; expected \"proto2\" or \"proto3\"", val.value));
            SyntaxVersion::Proto2
        };
        let end = semi.map_or(val.span, |s| s.span);
        Some(SyntaxDecl {
            keyword_span: kw.span,
            version,
            raw_value: val.value,
            value_span: val.span,
            span: kw.span.merge(end),
        })
    }

    fn parse_package(&mut self) -> Option<PackageDecl> {
        let kw = self.bump()?;
        let mut parts = Vec::new();
        if let Some(first) = self.expect_ident("package name") {
            parts.push(first);
            while self.eat(TokenKind::Dot).is_some() {
                if let Some(part) = self.expect_ident("package segment") {
                    parts.push(part);
                } else {
                    break;
                }
            }
        } else {
            self.sync_to_stmt_end(false);
            return None;
        }
        let end_span = self.expect(TokenKind::Semi, "`;`").map_or_else(
            || parts.last().map_or(kw.span, |p| p.span),
            |s| s.span,
        );
        Some(PackageDecl { keyword_span: kw.span, parts, span: kw.span.merge(end_span) })
    }

    fn parse_import(&mut self) -> Option<ImportDecl> {
        let kw = self.bump()?;
        let modifier = if let Some(m) = self.eat_ident("public") {
            Some((ImportModifier::Public, m.span))
        } else if let Some(m) = self.eat_ident("weak") {
            Some((ImportModifier::Weak, m.span))
        } else {
            None
        };
        let Some(path) = self.parse_string_part() else {
            self.error(self.current_span(), "Expected import path string");
            self.sync_to_stmt_end(false);
            return None;
        };
        let end_span = self.expect(TokenKind::Semi, "`;`").map_or(path.span, |s| s.span);
        Some(ImportDecl { keyword_span: kw.span, modifier, path, span: kw.span.merge(end_span) })
    }

    fn parse_type_ref(&mut self) -> Option<TypeRef> {
        let start_tok = self.peek()?;
        let leading_dot = self.eat(TokenKind::Dot).is_some();
        let first = self.eat(TokenKind::Ident)?;
        let mut parts = vec![IdentPart { name: first.text(self.src).to_owned(), span: first.span }];
        let mut end = first.span;
        while self.eat(TokenKind::Dot).is_some() {
            if let Some(next) = self.eat(TokenKind::Ident) {
                end = next.span;
                parts.push(IdentPart { name: next.text(self.src).to_owned(), span: next.span });
            } else {
                self.error(self.current_span(), "Expected identifier after `.`");
                break;
            }
        }
        Some(TypeRef { leading_dot, parts, span: start_tok.span.merge(end) })
    }

    fn parse_option_name(&mut self) -> Option<OptionName> {
        let start = self.peek()?.span;
        let mut parts = Vec::new();
        let mut end = start;
        loop {
            if self.eat(TokenKind::LParen).is_some() {
                if let Some(ext) = self.parse_type_ref() {
                    end = ext.span;
                    parts.push(OptionNamePart::Extension(ext));
                } else {
                    self.error(self.current_span(), "Expected extension option name");
                }
                if let Some(rp) = self.expect(TokenKind::RParen, "`)`") {
                    end = rp.span;
                }
            } else if let Some(ident) = self.eat(TokenKind::Ident) {
                end = ident.span;
                parts.push(OptionNamePart::Ident(IdentPart { name: ident.text(self.src).to_owned(), span: ident.span }));
            } else {
                break;
            }
            if self.eat(TokenKind::Dot).is_none() {
                break;
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(OptionName { parts, span: start.merge(end) })
        }
    }

    fn parse_option_value(&mut self) -> Option<OptionValue> {
        let tok = self.peek()?;
        match tok.kind {
            TokenKind::StringLit => self.parse_string_part().map(OptionValue::String),
            TokenKind::LBrace => {
                let span = self.skip_braced_aggregate();
                Some(OptionValue::Aggregate(span))
            }
            TokenKind::Minus | TokenKind::Plus => {
                let sign = self.bump()?;
                let neg = sign.kind == TokenKind::Minus;
                if let Some(num) = self.eat(TokenKind::IntLit) {
                    let span = sign.span.merge(num.span);
                    if let Some(v) = lexer::parse_int_literal(num.text(self.src), neg) {
                        Some(OptionValue::Int(v, span))
                    } else {
                        Some(OptionValue::Float(span))
                    }
                } else if let Some(num) = self.eat(TokenKind::FloatLit) {
                    Some(OptionValue::Float(sign.span.merge(num.span)))
                } else if let Some(id) = self.eat(TokenKind::Ident) {
                    Some(OptionValue::Float(sign.span.merge(id.span)))
                } else {
                    self.error(sign.span, "Expected numeric literal after sign");
                    None
                }
            }
            TokenKind::IntLit => {
                let num = self.bump()?;
                if let Some(v) = lexer::parse_int_literal(num.text(self.src), false) {
                    Some(OptionValue::Int(v, num.span))
                } else {
                    Some(OptionValue::Float(num.span))
                }
            }
            TokenKind::FloatLit => {
                let num = self.bump()?;
                Some(OptionValue::Float(num.span))
            }
            TokenKind::Ident => {
                let id = self.bump()?;
                let text = id.text(self.src);
                if text == "true" {
                    Some(OptionValue::Bool(true, id.span))
                } else if text == "false" {
                    Some(OptionValue::Bool(false, id.span))
                } else {
                    Some(OptionValue::Ident(IdentPart { name: text.to_owned(), span: id.span }))
                }
            }
            _ => None,
        }
    }

    fn skip_braced_aggregate(&mut self) -> ByteSpan {
        let open = self.bump().unwrap();
        let mut depth = 1u32;
        let mut end = open.span;
        while let Some(tok) = self.bump() {
            end = tok.span;
            match tok.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return open.span.merge(end);
                    }
                }
                _ => {}
            }
        }
        self.error(open.span, "Unterminated option aggregate `{`");
        open.span.merge(end)
    }

    fn parse_option_stmt(&mut self) -> Option<OptionDecl> {
        let kw = self.bump()?;
        let Some(name) = self.parse_option_name() else {
            self.error(self.current_span(), "Expected option name");
            self.sync_to_stmt_end(true);
            return None;
        };
        let mut end = name.span;
        let value = if self.expect(TokenKind::Eq, "`=`").is_some() {
            let v = self.parse_option_value();
            if v.is_none() {
                self.error(self.current_span(), "Expected option value");
            }
            v
        } else {
            None
        };
        if let Some(semi) = self.expect(TokenKind::Semi, "`;`") {
            end = semi.span;
        }
        Some(OptionDecl { keyword_span: Some(kw.span), name, value, span: kw.span.merge(end) })
    }

    fn parse_compact_options(&mut self) -> Vec<OptionDecl> {
        let mut out = Vec::new();
        if self.eat(TokenKind::LBracket).is_none() {
            return out;
        }
        while !self.at_eof() && !self.at(TokenKind::RBracket) {
            let Some(name) = self.parse_option_name() else {
                self.error(self.current_span(), "Expected field option name");
                while !self.at_eof() && !self.at(TokenKind::Comma) && !self.at(TokenKind::RBracket) && !self.at(TokenKind::Semi) {
                    self.bump();
                }
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
                continue;
            };
            let start = name.span;
            let value = if self.expect(TokenKind::Eq, "`=`").is_some() {
                self.parse_option_value()
            } else {
                None
            };
            let end = self.tokens.get(self.pos.saturating_sub(1)).map_or(start, |t| t.span);
            out.push(OptionDecl { keyword_span: None, name, value, span: start.merge(end) });
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect(TokenKind::RBracket, "`]`");
        out
    }

    fn parse_signed_int(&mut self) -> Option<(i64, ByteSpan)> {
        let sign = if self.at(TokenKind::Minus) || self.at(TokenKind::Plus) {
            self.bump()
        } else {
            None
        };
        let neg = sign.is_some_and(|s| s.kind == TokenKind::Minus);
        let num = self.eat(TokenKind::IntLit)?;
        let span = sign.map_or(num.span, |s| s.span.merge(num.span));
        let val = lexer::parse_int_literal(num.text(self.src), neg)?;
        Some((val, span))
    }

    fn parse_number_ranges(&mut self) -> Vec<NumberRange> {
        let mut ranges = Vec::new();
        while !self.at_eof() && !self.at(TokenKind::Semi) && !self.at(TokenKind::LBracket) && !self.at(TokenKind::RBrace) {
            let Some((start, start_span)) = self.parse_signed_int() else {
                self.error(self.current_span(), "Expected field number or range");
                break;
            };
            let mut end = None;
            let mut to_max = false;
            let mut to_kw_span = None;
            let mut max_kw_span = None;
            let mut span = start_span;
            if let Some(to_kw) = self.eat_ident("to") {
                to_kw_span = Some(to_kw.span);
                if let Some(max_kw) = self.eat_ident("max") {
                    to_max = true;
                    max_kw_span = Some(max_kw.span);
                    span = start_span.merge(max_kw.span);
                } else if let Some((e, end_span)) = self.parse_signed_int() {
                    end = Some(e);
                    span = start_span.merge(end_span);
                } else {
                    self.error(self.current_span(), "Expected range upper bound or `max`");
                }
            }
            ranges.push(NumberRange { start, end, to_max, to_kw_span, max_kw_span, span });
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        ranges
    }

    fn parse_reserved(&mut self) -> ReservedDecl {
        let kw = self.bump().unwrap();
        let mut ranges = Vec::new();
        let mut names = Vec::new();
        if self.at(TokenKind::StringLit) {
            while let Some(s) = self.parse_string_part() {
                names.push(s);
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
        } else if self.at(TokenKind::Ident) {
            // Editions allow unquoted identifiers in `reserved foo, bar;`.
            while let Some(id) = self.eat(TokenKind::Ident) {
                names.push(StringPart { value: id.text(self.src).to_owned(), span: id.span, inner_span: id.span });
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
        } else {
            ranges = self.parse_number_ranges();
        }
        let end = self.expect(TokenKind::Semi, "`;`").map_or(kw.span, |s| s.span);
        ReservedDecl { keyword_span: kw.span, ranges, names, span: kw.span.merge(end) }
    }

    fn parse_extensions(&mut self) -> ExtensionsDecl {
        let kw = self.bump().unwrap();
        let ranges = self.parse_number_ranges();
        let options = if self.at(TokenKind::LBracket) { self.parse_compact_options() } else { Vec::new() };
        let end = self.expect(TokenKind::Semi, "`;`").map_or(kw.span, |s| s.span);
        ExtensionsDecl { keyword_span: kw.span, ranges, options, span: kw.span.merge(end) }
    }

    fn parse_message(&mut self) -> Option<MessageDecl> {
        let kw = self.bump()?;
        let Some(name) = self.expect_ident("message name") else {
            self.sync_to_stmt_end(true);
            return None;
        };
        if self.expect(TokenKind::LBrace, "`{`").is_none() {
            self.sync_to_stmt_end(true);
            return None;
        }
        let mut decl = MessageDecl {
            keyword_span: kw.span,
            name,
            fields: Vec::new(),
            oneofs: Vec::new(),
            messages: Vec::new(),
            enums: Vec::new(),
            extends: Vec::new(),
            reserved: Vec::new(),
            extensions: Vec::new(),
            options: Vec::new(),
            span: kw.span,
        };
        while !self.at_eof() && !self.at(TokenKind::RBrace) {
            if self.eat(TokenKind::Semi).is_some() {
                continue;
            }
            if self.is_nested_message_start() {
                if let Some(m) = self.parse_message() {
                    decl.messages.push(m);
                }
            } else if self.is_nested_enum_start() {
                if let Some(e) = self.parse_enum() {
                    decl.enums.push(e);
                }
            } else if self.is_oneof_start() {
                if let Some(o) = self.parse_oneof() {
                    decl.oneofs.push(o);
                }
            } else if self.at_ident("reserved") && !self.looks_like_field_after_keyword() {
                decl.reserved.push(self.parse_reserved());
            } else if self.at_ident("extensions") && !self.looks_like_field_after_keyword() {
                decl.extensions.push(self.parse_extensions());
            } else if self.at_ident("extend") && !self.looks_like_field_after_keyword() {
                if let Some(ext) = self.parse_extend() {
                    decl.extends.push(ext);
                }
            } else if self.at_ident("option") && !self.looks_like_field_after_keyword() {
                if let Some(opt) = self.parse_option_stmt() {
                    decl.options.push(opt);
                }
            } else if let Some(field) = self.parse_field(true) {
                decl.fields.push(field);
            } else {
                let tok = self.peek().unwrap();
                self.error(tok.span, format!("Unexpected token `{}` in message body", tok.text(self.src)));
                self.sync_to_stmt_end(true);
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span);
        decl.span = kw.span.merge(end);
        Some(decl)
    }

    fn is_nested_message_start(&self) -> bool {
        self.at_ident("message")
            && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Ident)
            && self.peek_n(2).is_some_and(|t| t.kind == TokenKind::LBrace)
    }

    fn is_nested_enum_start(&self) -> bool {
        self.at_ident("enum")
            && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Ident)
            && self.peek_n(2).is_some_and(|t| t.kind == TokenKind::LBrace)
    }

    fn is_oneof_start(&self) -> bool {
        self.at_ident("oneof")
            && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Ident)
            && self.peek_n(2).is_some_and(|t| t.kind == TokenKind::LBrace)
    }

    /// True when a keyword like `option` or `reserved` is used as a field type (`option foo = 1;`).
    fn looks_like_field_after_keyword(&self) -> bool {
        self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Ident)
            && self.peek_n(2).is_some_and(|t| t.kind == TokenKind::Eq)
            && self.peek_n(3).is_some_and(|t| t.kind == TokenKind::IntLit)
    }

    fn parse_oneof(&mut self) -> Option<OneofDecl> {
        let kw = self.bump()?;
        let name = self.expect_ident("oneof name")?;
        if self.expect(TokenKind::LBrace, "`{`").is_none() {
            self.sync_to_stmt_end(true);
            return None;
        }
        let mut fields = Vec::new();
        let mut options = Vec::new();
        while !self.at_eof() && !self.at(TokenKind::RBrace) {
            if self.eat(TokenKind::Semi).is_some() {
                continue;
            }
            if self.at_ident("option") && !self.looks_like_field_after_keyword() {
                if let Some(opt) = self.parse_option_stmt() {
                    options.push(opt);
                }
            } else if let Some(field) = self.parse_field(false) {
                fields.push(field);
            } else {
                let tok = self.peek().unwrap();
                self.error(tok.span, format!("Unexpected token `{}` in oneof body", tok.text(self.src)));
                self.sync_to_stmt_end(true);
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span);
        Some(OneofDecl { keyword_span: kw.span, name, fields, options, span: kw.span.merge(end) })
    }

    fn parse_field(&mut self, allow_label: bool) -> Option<FieldDecl> {
        let start_span = self.peek()?.span;
        let label = if allow_label {
            if let Some(tok) = self.peek()
                && tok.kind == TokenKind::Ident
                && !self.peek_n(1).is_some_and(|n| n.kind == TokenKind::Eq)
            {
                match tok.text(self.src) {
                    "optional" => {
                        self.bump();
                        Some((FieldLabel::Optional, tok.span))
                    }
                    "required" => {
                        self.bump();
                        Some((FieldLabel::Required, tok.span))
                    }
                    "repeated" => {
                        self.bump();
                        Some((FieldLabel::Repeated, tok.span))
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };

        // Map field: `map<KeyType, ValueType> name = N [opts];`
        let kind = if self.at_ident("map") && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::LAngle) {
            let map_kw = self.bump()?;
            self.bump(); // `<`
            let Some(key_type) = self.parse_type_ref() else {
                self.error(self.current_span(), "Expected map key type");
                self.sync_to_stmt_end(true);
                return None;
            };
            self.expect(TokenKind::Comma, "`,`");
            let Some(value_type) = self.parse_type_ref() else {
                self.error(self.current_span(), "Expected map value type");
                self.sync_to_stmt_end(true);
                return None;
            };
            self.expect(TokenKind::RAngle, "`>`");
            FieldKind::Map { map_kw_span: map_kw.span, key_type, value_type }
        } else if self.at_ident("group") && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Ident) {
            let group_kw = self.bump()?;
            FieldKind::Group { group_kw_span: group_kw.span }
        } else {
            let ty = self.parse_type_ref()?;
            FieldKind::Normal { ty }
        };

        let Some(name) = self.expect_ident("field name") else {
            self.sync_to_stmt_end(true);
            return None;
        };
        let mut number = None;
        let mut number_span = None;
        if self.expect(TokenKind::Eq, "`=`").is_some() {
            if let Some((n, n_span)) = self.parse_signed_int() {
                number = Some(n);
                number_span = Some(n_span);
            } else {
                self.error(self.current_span(), "Expected field number");
            }
        }
        let options = if self.at(TokenKind::LBracket) { self.parse_compact_options() } else { Vec::new() };
        let end_span = if matches!(kind, FieldKind::Group { .. }) && self.at(TokenKind::LBrace) {
            self.skip_braced_aggregate()
        } else {
            self.expect(TokenKind::Semi, "`;`")
                .map_or_else(|| number_span.unwrap_or(name.span), |s| s.span)
        };
        Some(FieldDecl { label, kind, name, number, number_span, options, span: start_span.merge(end_span) })
    }

    fn parse_enum(&mut self) -> Option<EnumDecl> {
        let kw = self.bump()?;
        let Some(name) = self.expect_ident("enum name") else {
            self.sync_to_stmt_end(true);
            return None;
        };
        if self.expect(TokenKind::LBrace, "`{`").is_none() {
            self.sync_to_stmt_end(true);
            return None;
        }
        let mut values = Vec::new();
        let mut reserved = Vec::new();
        let mut options = Vec::new();
        while !self.at_eof() && !self.at(TokenKind::RBrace) {
            if self.eat(TokenKind::Semi).is_some() {
                continue;
            }
            if self.at_ident("option") && !self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Eq) {
                if let Some(opt) = self.parse_option_stmt() {
                    options.push(opt);
                }
            } else if self.at_ident("reserved") && !self.peek_n(1).is_some_and(|t| t.kind == TokenKind::Eq) {
                reserved.push(self.parse_reserved());
            } else if let Some(val_name) = self.eat(TokenKind::Ident) {
                let name_part = IdentPart { name: val_name.text(self.src).to_owned(), span: val_name.span };
                let mut number = None;
                let mut number_span = None;
                if self.expect(TokenKind::Eq, "`=`").is_some() {
                    if let Some((n, n_span)) = self.parse_signed_int() {
                        number = Some(n);
                        number_span = Some(n_span);
                    } else {
                        self.error(self.current_span(), "Expected enum value number");
                    }
                }
                let val_opts = if self.at(TokenKind::LBracket) { self.parse_compact_options() } else { Vec::new() };
                let end = self.expect(TokenKind::Semi, "`;`").map_or(val_name.span, |s| s.span);
                values.push(EnumValueDecl {
                    name: name_part,
                    number,
                    number_span,
                    options: val_opts,
                    span: val_name.span.merge(end),
                });
            } else {
                let tok = self.peek().unwrap();
                self.error(tok.span, format!("Unexpected token `{}` in enum body", tok.text(self.src)));
                self.sync_to_stmt_end(true);
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span);
        Some(EnumDecl { keyword_span: kw.span, name, values, reserved, options, span: kw.span.merge(end) })
    }

    fn parse_service(&mut self) -> Option<ServiceDecl> {
        let kw = self.bump()?;
        let Some(name) = self.expect_ident("service name") else {
            self.sync_to_stmt_end(true);
            return None;
        };
        if self.expect(TokenKind::LBrace, "`{`").is_none() {
            self.sync_to_stmt_end(true);
            return None;
        }
        let mut rpcs = Vec::new();
        let mut options = Vec::new();
        while !self.at_eof() && !self.at(TokenKind::RBrace) {
            if self.eat(TokenKind::Semi).is_some() {
                continue;
            }
            if self.at_ident("rpc") {
                if let Some(rpc) = self.parse_rpc() {
                    rpcs.push(rpc);
                }
            } else if self.at_ident("option") {
                if let Some(opt) = self.parse_option_stmt() {
                    options.push(opt);
                }
            } else {
                let tok = self.peek().unwrap();
                self.error(tok.span, format!("Unexpected token `{}` in service body", tok.text(self.src)));
                self.sync_to_stmt_end(true);
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span);
        Some(ServiceDecl { keyword_span: kw.span, name, rpcs, options, span: kw.span.merge(end) })
    }

    fn parse_rpc(&mut self) -> Option<RpcDecl> {
        let kw = self.bump()?;
        let name = self.expect_ident("rpc name")?;
        self.expect(TokenKind::LParen, "`(`");
        let req_stream = self.eat_ident("stream").map(|t| t.span);
        let req_type = self.parse_type_ref();
        if req_type.is_none() {
            self.error(self.current_span(), "Expected request message type");
        }
        self.expect(TokenKind::RParen, "`)`");
        let returns_kw_span = self.eat_ident("returns").map(|t| t.span);
        if returns_kw_span.is_none() {
            self.error(self.current_span(), "Expected `returns`");
        }
        self.expect(TokenKind::LParen, "`(`");
        let resp_stream = self.eat_ident("stream").map(|t| t.span);
        let resp_type = self.parse_type_ref();
        if resp_type.is_none() {
            self.error(self.current_span(), "Expected response message type");
        }
        self.expect(TokenKind::RParen, "`)`");
        let mut options = Vec::new();
        let end = if self.eat(TokenKind::LBrace).is_some() {
            while !self.at_eof() && !self.at(TokenKind::RBrace) {
                if self.eat(TokenKind::Semi).is_some() {
                    continue;
                }
                if self.at_ident("option") {
                    if let Some(opt) = self.parse_option_stmt() {
                        options.push(opt);
                    }
                } else {
                    let tok = self.peek().unwrap();
                    self.error(tok.span, format!("Unexpected token `{}` in rpc body", tok.text(self.src)));
                    self.sync_to_stmt_end(true);
                }
            }
            self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span)
        } else {
            self.expect(TokenKind::Semi, "`;` or `{`").map_or(name.span, |s| s.span)
        };
        Some(RpcDecl {
            keyword_span: kw.span,
            name,
            req_stream,
            req_type,
            returns_kw_span,
            resp_stream,
            resp_type,
            options,
            span: kw.span.merge(end),
        })
    }

    fn parse_extend(&mut self) -> Option<ExtendDecl> {
        let kw = self.bump()?;
        let Some(target) = self.parse_type_ref() else {
            self.error(self.current_span(), "Expected target message type after `extend`");
            self.sync_to_stmt_end(true);
            return None;
        };
        if self.expect(TokenKind::LBrace, "`{`").is_none() {
            self.sync_to_stmt_end(true);
            return None;
        }
        let mut fields = Vec::new();
        while !self.at_eof() && !self.at(TokenKind::RBrace) {
            if self.eat(TokenKind::Semi).is_some() {
                continue;
            }
            if let Some(field) = self.parse_field(true) {
                fields.push(field);
            } else {
                let tok = self.peek().unwrap();
                self.error(tok.span, format!("Unexpected token `{}` in extend body", tok.text(self.src)));
                self.sync_to_stmt_end(true);
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").map_or_else(|| self.current_span(), |r| r.span);
        Some(ExtendDecl { keyword_span: kw.span, target, fields, span: kw.span.merge(end) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proto3_messages_maps_oneofs_enums_and_services() {
        let src = r#"
syntax = "proto3";
package acme.notes.v1;

import public "google/protobuf/timestamp.proto";
import "common/types.proto";

option go_package = "example.com/notes/v1;notesv1";

message Note {
  option deprecated = true;
  int64 id = 1;
  string message = 2;
  map<string, .acme.notes.v1.Note.Meta> labels = 3;
  oneof payload {
    string text = 4;
    bytes raw = 5 [deprecated = true];
  }
  reserved 6, 10 to 15, 100 to max;
  reserved "old_field";

  message Meta {
    Status status = 1;
  }

  enum Status {
    option allow_alias = true;
    STATUS_UNSPECIFIED = 0;
    STATUS_OK = 1;
    STATUS_DONE = 1;
  }
}

service NotesService {
  rpc StreamNotes(stream Note) returns (stream Note) {
    option (google.api.http) = {
      get: "/v1/notes"
    };
  }
}
"#;
        let file = parse(src);
        assert!(file.errors.is_empty(), "{:?}", file.errors);
        assert_eq!(file.effective_syntax(), SyntaxVersion::Proto3);
        let pkg: String = file.package.as_ref().unwrap().parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(".");
        assert_eq!(pkg, "acme.notes.v1");
        assert_eq!(file.imports.len(), 2);
        assert_eq!(file.imports[0].modifier.map(|m| m.0), Some(ImportModifier::Public));
        assert_eq!(file.messages.len(), 1);
        let note = &file.messages[0];
        assert!(note.is_deprecated());
        assert_eq!(note.fields.len(), 3);
        assert_eq!(note.fields[1].name.name, "message");
        assert_eq!(note.oneofs.len(), 1);
        assert_eq!(note.oneofs[0].fields.len(), 2);
        assert_eq!(note.messages.len(), 1);
        assert_eq!(note.enums.len(), 1);
        assert!(note.enums[0].allow_alias());
        assert_eq!(file.services.len(), 1);
        assert!(file.services[0].rpcs[0].req_stream.is_some());
    }
}
