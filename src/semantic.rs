//! Semantic highlighting projection for Protocol Buffers documents.

use crate::lexer::CommentKind;
use crate::parser::{
    EnumDecl, ExtendDecl, FieldDecl, FieldKind, MessageDecl, NumberRange, OneofDecl, OptionDecl, OptionNamePart,
    OptionValue, ProtoFile, ReservedDecl, RpcDecl, ServiceDecl, TypeRef,
};
use crate::span::{ByteSpan, LineIndex};
use crate::symbols::{FileAnalysis, SymbolKind};
use openidea_plugin::semantic_tokens::{SemanticToken, TokenKind, TokenModifier};

#[derive(Clone, Debug)]
struct RawToken {
    span: ByteSpan,
    kind: TokenKind,
    modifiers: Vec<TokenModifier>,
    priority: u8,
}

pub fn build_semantic_tokens(src: &str, ast: &ProtoFile, analysis: &FileAnalysis) -> Vec<SemanticToken> {
    let mut raw: Vec<RawToken> = Vec::new();

    // 1. Comments (single-line and multi-line block comments).
    for c in &ast.comments {
        let mut mods = Vec::new();
        if c.kind == CommentKind::Line && src[c.span.start..c.span.end].starts_with("///") {
            mods.push(TokenModifier::Documentation);
        }
        push(&mut raw, c.span, TokenKind::Comment, mods, 1);
    }

    // 2. Top-level syntax / edition / package / imports / options.
    if let Some(syn) = &ast.syntax {
        push(&mut raw, syn.keyword_span, TokenKind::Keyword, vec![], 2);
        push(&mut raw, syn.value_span, TokenKind::String, vec![], 2);
    }
    if let Some(pkg) = &ast.package {
        push(&mut raw, pkg.keyword_span, TokenKind::Keyword, vec![], 2);
        for part in &pkg.parts {
            push(&mut raw, part.span, TokenKind::Namespace, vec![TokenModifier::Declaration], 3);
        }
    }
    for imp in &ast.imports {
        push(&mut raw, imp.keyword_span, TokenKind::Keyword, vec![], 2);
        if let Some((_, m_span)) = imp.modifier {
            push(&mut raw, m_span, TokenKind::Keyword, vec![], 2);
        }
        push(&mut raw, imp.path.span, TokenKind::String, vec![], 2);
    }
    for opt in &ast.options {
        emit_option(&mut raw, opt);
    }

    // 3. Structural declarations.
    for msg in &ast.messages {
        emit_message(&mut raw, msg);
    }
    for en in &ast.enums {
        emit_enum(&mut raw, en);
    }
    for svc in &ast.services {
        emit_service(&mut raw, svc);
    }
    for ext in &ast.extends {
        emit_extend(&mut raw, ext);
    }

    // 4. Resolved semantic references and namespace prefixes (highest priority).
    for ns in &analysis.namespace_segments {
        push(&mut raw, ns.span, TokenKind::Namespace, vec![], 5);
    }
    for r in &analysis.references {
        let kind = match r.target_kind {
            SymbolKind::Message => TokenKind::Struct,
            SymbolKind::Enum => TokenKind::Enum,
            SymbolKind::Service => TokenKind::Interface,
            SymbolKind::EnumValue => TokenKind::EnumMember,
            SymbolKind::Rpc => TokenKind::Method,
            SymbolKind::Field | SymbolKind::Oneof => TokenKind::Property,
        };
        let mut mods = Vec::new();
        if r.target_kind == SymbolKind::EnumValue {
            mods.push(TokenModifier::Readonly);
        }
        if r.target_well_known {
            mods.push(TokenModifier::DefaultLibrary);
        }
        if r.target_deprecated {
            mods.push(TokenModifier::Deprecated);
        }
        push(&mut raw, r.span, kind, mods, 6);
    }
    for unresolved in &analysis.unresolved_types {
        if let Some(last) = unresolved.ty.last_part() {
            push(&mut raw, last.span, TokenKind::Type, vec![], 4);
        }
    }

    // Sort by start offset; higher priority wins on overlapping spans.
    raw.sort_by(|a, b| a.span.start.cmp(&b.span.start).then_with(|| b.priority.cmp(&a.priority)).then_with(|| a.span.end.cmp(&b.span.end)));

    let lines = LineIndex::new(src);
    let mut out = Vec::with_capacity(raw.len());
    let mut cursor_end = 0usize;

    for tok in raw {
        if tok.span.is_empty() || tok.span.start < cursor_end {
            continue;
        }
        cursor_end = tok.span.end;
        for range in lines.single_line_ranges(src, tok.span) {
            let mut item = SemanticToken::new(range, tok.kind);
            item.modifiers = tok.modifiers.clone();
            out.push(item);
        }
    }

    out
}

fn push(out: &mut Vec<RawToken>, span: ByteSpan, kind: TokenKind, modifiers: Vec<TokenModifier>, priority: u8) {
    if !span.is_empty() {
        out.push(RawToken { span, kind, modifiers, priority });
    }
}

fn emit_message(out: &mut Vec<RawToken>, msg: &MessageDecl) {
    push(out, msg.keyword_span, TokenKind::Keyword, vec![], 2);
    let mut name_mods = vec![TokenModifier::Declaration];
    if msg.is_deprecated() {
        name_mods.push(TokenModifier::Deprecated);
    }
    push(out, msg.name.span, TokenKind::Struct, name_mods, 5);

    for opt in &msg.options {
        emit_option(out, opt);
    }
    for res in &msg.reserved {
        emit_reserved(out, res);
    }
    for ext_range in &msg.extensions {
        push(out, ext_range.keyword_span, TokenKind::Keyword, vec![], 2);
        for r in &ext_range.ranges {
            emit_number_range(out, r);
        }
        for opt in &ext_range.options {
            emit_option(out, opt);
        }
    }
    for field in &msg.fields {
        emit_field(out, field);
    }
    for oneof in &msg.oneofs {
        emit_oneof(out, oneof);
    }
    for nested_msg in &msg.messages {
        emit_message(out, nested_msg);
    }
    for nested_enum in &msg.enums {
        emit_enum(out, nested_enum);
    }
    for ext in &msg.extends {
        emit_extend(out, ext);
    }
}

fn emit_oneof(out: &mut Vec<RawToken>, oneof: &OneofDecl) {
    push(out, oneof.keyword_span, TokenKind::Keyword, vec![], 2);
    push(out, oneof.name.span, TokenKind::Property, vec![TokenModifier::Declaration], 5);
    for opt in &oneof.options {
        emit_option(out, opt);
    }
    for field in &oneof.fields {
        emit_field(out, field);
    }
}

fn emit_field(out: &mut Vec<RawToken>, field: &FieldDecl) {
    if let Some((_, label_span)) = field.label {
        push(out, label_span, TokenKind::Modifier, vec![], 2);
    }
    match &field.kind {
        FieldKind::Normal { ty } => emit_scalar_if_applicable(out, ty),
        FieldKind::Map { map_kw_span, key_type, value_type } => {
            push(out, *map_kw_span, TokenKind::Keyword, vec![], 2);
            emit_scalar_if_applicable(out, key_type);
            emit_scalar_if_applicable(out, value_type);
        }
        FieldKind::Group { group_kw_span } => {
            push(out, *group_kw_span, TokenKind::Keyword, vec![], 2);
        }
    }
    let mut name_mods = vec![TokenModifier::Declaration];
    if field.is_deprecated() {
        name_mods.push(TokenModifier::Deprecated);
    }
    push(out, field.name.span, TokenKind::Property, name_mods, 5);
    if let Some(num_span) = field.number_span {
        push(out, num_span, TokenKind::Number, vec![], 2);
    }
    for opt in &field.options {
        emit_option(out, opt);
    }
}

fn emit_scalar_if_applicable(out: &mut Vec<RawToken>, ty: &TypeRef) {
    if ty.is_scalar() {
        push(out, ty.span, TokenKind::Type, vec![TokenModifier::DefaultLibrary], 4);
    }
}

fn emit_enum(out: &mut Vec<RawToken>, en: &EnumDecl) {
    push(out, en.keyword_span, TokenKind::Keyword, vec![], 2);
    let mut name_mods = vec![TokenModifier::Declaration];
    if en.is_deprecated() {
        name_mods.push(TokenModifier::Deprecated);
    }
    push(out, en.name.span, TokenKind::Enum, name_mods, 5);

    for opt in &en.options {
        emit_option(out, opt);
    }
    for res in &en.reserved {
        emit_reserved(out, res);
    }
    for val in &en.values {
        let mut mods = vec![TokenModifier::Declaration, TokenModifier::Readonly];
        if val.is_deprecated() {
            mods.push(TokenModifier::Deprecated);
        }
        push(out, val.name.span, TokenKind::EnumMember, mods, 5);
        if let Some(num_span) = val.number_span {
            push(out, num_span, TokenKind::Number, vec![], 2);
        }
        for opt in &val.options {
            emit_option(out, opt);
        }
    }
}

fn emit_service(out: &mut Vec<RawToken>, svc: &ServiceDecl) {
    push(out, svc.keyword_span, TokenKind::Keyword, vec![], 2);
    let mut name_mods = vec![TokenModifier::Declaration];
    if svc.is_deprecated() {
        name_mods.push(TokenModifier::Deprecated);
    }
    push(out, svc.name.span, TokenKind::Interface, name_mods, 5);

    for opt in &svc.options {
        emit_option(out, opt);
    }
    for rpc in &svc.rpcs {
        emit_rpc(out, rpc);
    }
}

fn emit_rpc(out: &mut Vec<RawToken>, rpc: &RpcDecl) {
    push(out, rpc.keyword_span, TokenKind::Keyword, vec![], 2);
    let mut name_mods = vec![TokenModifier::Declaration];
    if rpc.is_deprecated() {
        name_mods.push(TokenModifier::Deprecated);
    }
    push(out, rpc.name.span, TokenKind::Method, name_mods, 5);
    if let Some(s) = rpc.req_stream {
        push(out, s, TokenKind::Keyword, vec![], 2);
    }
    if let Some(r) = rpc.returns_kw_span {
        push(out, r, TokenKind::Keyword, vec![], 2);
    }
    if let Some(s) = rpc.resp_stream {
        push(out, s, TokenKind::Keyword, vec![], 2);
    }
    for opt in &rpc.options {
        emit_option(out, opt);
    }
}

fn emit_extend(out: &mut Vec<RawToken>, ext: &ExtendDecl) {
    push(out, ext.keyword_span, TokenKind::Keyword, vec![], 2);
    for field in &ext.fields {
        emit_field(out, field);
    }
}

fn emit_reserved(out: &mut Vec<RawToken>, res: &ReservedDecl) {
    push(out, res.keyword_span, TokenKind::Keyword, vec![], 2);
    for r in &res.ranges {
        emit_number_range(out, r);
    }
    for name in &res.names {
        push(out, name.span, TokenKind::String, vec![], 2);
    }
}

fn emit_number_range(out: &mut Vec<RawToken>, r: &NumberRange) {
    if let Some(to_kw) = r.to_kw_span {
        push(out, to_kw, TokenKind::Keyword, vec![], 2);
    }
    if let Some(max_kw) = r.max_kw_span {
        push(out, max_kw, TokenKind::Keyword, vec![], 2);
    }
}

fn emit_option(out: &mut Vec<RawToken>, opt: &OptionDecl) {
    if let Some(kw) = opt.keyword_span {
        push(out, kw, TokenKind::Keyword, vec![], 2);
    }
    for part in &opt.name.parts {
        match part {
            OptionNamePart::Ident(id) => {
                let kind = if id.name == "deprecated" { TokenKind::Decorator } else { TokenKind::Property };
                push(out, id.span, kind, vec![], 3);
            }
            OptionNamePart::Extension(ext) => {
                // Lower priority than resolved type references so known extensions resolve cleanly.
                for p in &ext.parts {
                    push(out, p.span, TokenKind::Decorator, vec![], 3);
                }
            }
        }
    }
    if let Some(val) = &opt.value {
        match val {
            OptionValue::Bool(_, span) => push(out, *span, TokenKind::Keyword, vec![], 2),
            OptionValue::Int(_, span) | OptionValue::Float(span) => push(out, *span, TokenKind::Number, vec![], 2),
            OptionValue::String(s) => push(out, s.span, TokenKind::String, vec![], 2),
            OptionValue::Ident(id) => push(out, id.span, TokenKind::EnumMember, vec![TokenModifier::Readonly], 3),
            OptionValue::Aggregate(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::ImportContext;
    use crate::parser;
    use crate::symbols;

    #[test]
    fn emits_sorted_non_overlapping_tokens_for_all_constructs() {
        let src = r#"/* header
   comment */
syntax = "proto3";
package acme.v1;
message User {
  option deprecated = true;
  int64 id = 1;
  enum Role {
    ROLE_UNSPECIFIED = 0;
  }
  Role role = 2;
}
service Users {
  rpc GetUser(User) returns (User);
}
"#;
        let ast = parser::parse(src);
        let analysis = symbols::analyze_file("/proj/user.proto", src, &ast, &ImportContext::default());
        let tokens = build_semantic_tokens(src, &ast, &analysis);
        assert!(!tokens.is_empty());

        // Verify strict single-line, sorted, non-overlapping invariants.
        for pair in tokens.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            assert_eq!(a.range.start.line, a.range.end.line);
            assert!(a.range.end.character > a.range.start.character);
            assert!(
                a.range.end.line < b.range.start.line
                    || (a.range.end.line == b.range.start.line && a.range.end.character <= b.range.start.character),
                "overlapping tokens: {a:?} vs {b:?}"
            );
        }

        // Deprecated `User` reference inside `rpc GetUser(User)` carries Deprecated modifier.
        let deprecated_refs: Vec<_> = tokens
            .iter()
            .filter(|t| t.kind == TokenKind::Struct && t.modifiers.contains(&TokenModifier::Deprecated))
            .collect();
        assert!(deprecated_refs.len() >= 3); // declaration + req + resp
    }
}
