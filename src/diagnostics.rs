//! Static diagnostics for Protocol Buffers documents (syntax, field numbers, enums, imports, types).

use crate::config::PluginConfig;
use crate::imports::{ImportContext, ImportResolution};
use crate::parser::{
    EnumDecl, FieldDecl, FieldKind, FieldLabel, MessageDecl, ProtoFile, SyntaxVersion,
};
use crate::span::{ByteSpan, LineIndex};
use crate::symbols::FileAnalysis;
use openidea_plugin::{Diagnostic, Severity};
use std::collections::{HashMap, HashSet};

const SOURCE: &str = "protobuf";
const MAX_FIELD_NUMBER: i64 = 536_870_911; // 2^29 - 1
const RESERVED_IMPL_START: i64 = 19_000;
const RESERVED_IMPL_END: i64 = 19_999;

pub fn check(
    src: &str,
    ast: &ProtoFile,
    imports_ctx: &ImportContext,
    analysis: &FileAnalysis,
    config: &PluginConfig,
) -> Vec<Diagnostic> {
    if !config.enable_diagnostics {
        return Vec::new();
    }

    let lines = LineIndex::new(src);
    let mut out = Vec::new();
    let syntax = ast.effective_syntax();

    // 1. Lexer & parser errors.
    for err in &ast.errors {
        push(&mut out, &lines, src, err.span, Severity::Error, "proto-syntax", err.message.clone());
    }

    // 2. Import resolution & duplicate imports.
    let mut seen_imports: HashSet<&str> = HashSet::new();
    for (idx, imp) in ast.imports.iter().enumerate() {
        let span = if imp.path.inner_span.is_empty() { imp.path.span } else { imp.path.inner_span };
        if !seen_imports.insert(imp.path.value.as_str()) {
            let mut diag = make(
                &lines,
                src,
                imp.span,
                Severity::Warning,
                "proto-duplicate-import",
                format!("Duplicate import \"{}\"", imp.path.value),
            );
            diag.unnecessary = true;
            out.push(diag);
        }
        if matches!(imports_ctx.resolutions.get(idx), Some(ImportResolution::Missing)) {
            push(
                &mut out,
                &lines,
                src,
                span,
                Severity::Error,
                "proto-unresolved-import",
                format!(
                    "Cannot resolve import \"{}\". Configure import paths in Settings › Plugins › Protocol Buffers.",
                    imp.path.value
                ),
            );
        }
    }

    // 3. Duplicate top-level types.
    check_duplicate_type_names(&lines, src, &ast.messages, &ast.enums, &ast.services, &mut out);

    // 4. Messages, nested types, fields, oneofs, and reserved ranges.
    for msg in &ast.messages {
        check_message(&lines, src, msg, syntax, &mut out);
    }

    // 5. Top-level enums.
    for en in &ast.enums {
        check_enum(&lines, src, en, syntax, &mut out);
    }

    // 6. Top-level extend fields.
    for ext in &ast.extends {
        for field in &ext.fields {
            check_field_basics(&lines, src, field, syntax, &mut out);
        }
    }

    // 7. Unresolved type references.
    for unresolved in &analysis.unresolved_types {
        let name = unresolved.ty.full_name();
        let (severity, msg) = if imports_ctx.has_unresolved_imports {
            (
                Severity::Warning,
                format!("Unresolved type `{name}` (some imports could not be resolved)"),
            )
        } else {
            (Severity::Error, format!("Unresolved type `{name}`"))
        };
        push(&mut out, &lines, src, unresolved.ty.span, severity, "proto-unresolved-type", msg);
    }

    // 8. Deprecated symbol usages.
    for r in &analysis.references {
        if r.target_deprecated {
            let mut diag = make(
                &lines,
                src,
                r.span,
                Severity::Warning,
                "proto-deprecated-usage",
                format!("`{}` is deprecated", r.target_fqn),
            );
            diag.deprecated = true;
            out.push(diag);
        }
    }

    out
}

fn check_duplicate_type_names(
    lines: &LineIndex,
    src: &str,
    messages: &[MessageDecl],
    enums: &[EnumDecl],
    services: &[crate::parser::ServiceDecl],
    out: &mut Vec<Diagnostic>,
) {
    let mut seen: HashSet<&str> = HashSet::new();
    for msg in messages {
        if !seen.insert(msg.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                msg.name.span,
                Severity::Error,
                "proto-duplicate-type",
                format!("Duplicate symbol `{}` in this scope", msg.name.name),
            );
        }
    }
    for en in enums {
        if !seen.insert(en.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                en.name.span,
                Severity::Error,
                "proto-duplicate-type",
                format!("Duplicate symbol `{}` in this scope", en.name.name),
            );
        }
    }
    for svc in services {
        if !seen.insert(svc.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                svc.name.span,
                Severity::Error,
                "proto-duplicate-type",
                format!("Duplicate symbol `{}` in this scope", svc.name.name),
            );
        }
    }
}

fn check_message(
    lines: &LineIndex,
    src: &str,
    msg: &MessageDecl,
    syntax: SyntaxVersion,
    out: &mut Vec<Diagnostic>,
) {
    check_duplicate_type_names(lines, src, &msg.messages, &msg.enums, &[], out);

    let mut seen_numbers: HashMap<i64, ByteSpan> = HashMap::new();
    let mut seen_names: HashSet<&str> = HashSet::new();
    let reserved_names: HashSet<&str> =
        msg.reserved.iter().flat_map(|r| r.names.iter().map(|n| n.value.as_str())).collect();

    let all_fields = msg.fields.iter().chain(msg.oneofs.iter().flat_map(|o| o.fields.iter()));

    for field in all_fields {
        check_field_basics(lines, src, field, syntax, out);

        // Duplicate field name.
        if !seen_names.insert(field.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                field.name.span,
                Severity::Error,
                "proto-duplicate-field-name",
                format!("Duplicate field name `{}` in message `{}`", field.name.name, msg.name.name),
            );
        }

        // Reserved field name.
        if reserved_names.contains(field.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                field.name.span,
                Severity::Error,
                "proto-reserved-field-name",
                format!("Field name `{}` is reserved in message `{}`", field.name.name, msg.name.name),
            );
        }

        // Duplicate & reserved field numbers.
        if let (Some(num), Some(num_span)) = (field.number, field.number_span) {
            if seen_numbers.insert(num, num_span).is_some() {
                push(
                    out,
                    lines,
                    src,
                    num_span,
                    Severity::Error,
                    "proto-duplicate-field-number",
                    format!("Field number {num} is already used in message `{}`", msg.name.name),
                );
            }
            if msg.reserved.iter().any(|res| res.ranges.iter().any(|r| r.contains(num))) {
                push(
                    out,
                    lines,
                    src,
                    num_span,
                    Severity::Error,
                    "proto-reserved-field-number",
                    format!("Field number {num} is reserved in message `{}`", msg.name.name),
                );
            }
        }
    }

    for nested_msg in &msg.messages {
        check_message(lines, src, nested_msg, syntax, out);
    }
    for nested_enum in &msg.enums {
        check_enum(lines, src, nested_enum, syntax, out);
    }
    for ext in &msg.extends {
        for field in &ext.fields {
            check_field_basics(lines, src, field, syntax, out);
        }
    }
}

fn check_field_basics(
    lines: &LineIndex,
    src: &str,
    field: &FieldDecl,
    syntax: SyntaxVersion,
    out: &mut Vec<Diagnostic>,
) {
    if let (Some(num), Some(num_span)) = (field.number, field.number_span) {
        if num <= 0 || num > MAX_FIELD_NUMBER {
            push(
                out,
                lines,
                src,
                num_span,
                Severity::Error,
                "proto-invalid-field-number",
                format!("Field number {num} must be between 1 and {MAX_FIELD_NUMBER}"),
            );
        } else if (RESERVED_IMPL_START..=RESERVED_IMPL_END).contains(&num) {
            push(
                out,
                lines,
                src,
                num_span,
                Severity::Error,
                "proto-invalid-field-number",
                format!("Field numbers {RESERVED_IMPL_START} through {RESERVED_IMPL_END} are reserved for the Protobuf implementation"),
            );
        }
    }

    if let FieldKind::Map { key_type, .. } = &field.kind
        && !key_type.is_valid_map_key()
    {
        push(
            out,
            lines,
            src,
            key_type.span,
            Severity::Error,
            "proto-invalid-map-key",
            format!("`{}` cannot be used as a map key type (must be an integral type, bool, or string)", key_type.full_name()),
        );
    }

    if syntax == SyntaxVersion::Proto3 {
        if let Some((FieldLabel::Required, span)) = field.label {
            push(
                out,
                lines,
                src,
                span,
                Severity::Error,
                "proto-proto3-required",
                "Explicit `required` fields are not allowed in proto3".into(),
            );
        }
        for opt in &field.options {
            if opt.name.simple_name() == Some("default") {
                push(
                    out,
                    lines,
                    src,
                    opt.span,
                    Severity::Error,
                    "proto-proto3-default",
                    "Explicit default values are not allowed in proto3".into(),
                );
            }
        }
    }
}

fn check_enum(lines: &LineIndex, src: &str, en: &EnumDecl, syntax: SyntaxVersion, out: &mut Vec<Diagnostic>) {
    if syntax == SyntaxVersion::Proto3
        && let Some(first) = en.values.first()
        && let (Some(num), Some(num_span)) = (first.number, first.number_span)
        && num != 0
    {
        push(
            out,
            lines,
            src,
            num_span,
            Severity::Error,
            "proto-enum-zero-first",
            format!("The first enum value in proto3 enum `{}` must be 0", en.name.name),
        );
    }

    let allow_alias = en.allow_alias();
    let mut seen_names: HashSet<&str> = HashSet::new();
    let mut seen_numbers: HashSet<i64> = HashSet::new();
    let reserved_names: HashSet<&str> =
        en.reserved.iter().flat_map(|r| r.names.iter().map(|n| n.value.as_str())).collect();

    for val in &en.values {
        if !seen_names.insert(val.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                val.name.span,
                Severity::Error,
                "proto-duplicate-enum-name",
                format!("Duplicate enum value name `{}` in enum `{}`", val.name.name, en.name.name),
            );
        }
        if reserved_names.contains(val.name.name.as_str()) {
            push(
                out,
                lines,
                src,
                val.name.span,
                Severity::Error,
                "proto-reserved-enum-name",
                format!("Enum value name `{}` is reserved in enum `{}`", val.name.name, en.name.name),
            );
        }
        if let (Some(num), Some(num_span)) = (val.number, val.number_span) {
            if !allow_alias && !seen_numbers.insert(num) {
                push(
                    out,
                    lines,
                    src,
                    num_span,
                    Severity::Error,
                    "proto-duplicate-enum-value",
                    format!(
                        "Duplicate enum value {num} in enum `{}` (add `option allow_alias = true;` to permit aliases)",
                        en.name.name
                    ),
                );
            }
            if en.reserved.iter().any(|res| res.ranges.iter().any(|r| r.contains(num))) {
                push(
                    out,
                    lines,
                    src,
                    num_span,
                    Severity::Error,
                    "proto-reserved-enum-value",
                    format!("Enum value {num} is reserved in enum `{}`", en.name.name),
                );
            }
        }
    }
}

fn make(
    lines: &LineIndex,
    src: &str,
    span: ByteSpan,
    severity: Severity,
    code: &str,
    message: String,
) -> Diagnostic {
    let mut d = Diagnostic::new(lines.range(src, span), severity, message).code(code);
    d.source = Some(SOURCE.into());
    d
}

fn push(
    out: &mut Vec<Diagnostic>,
    lines: &LineIndex,
    src: &str,
    span: ByteSpan,
    severity: Severity,
    code: &str,
    message: String,
) {
    out.push(make(lines, src, span, severity, code, message));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports;
    use crate::parser;
    use crate::symbols;

    #[test]
    fn reports_field_enum_proto3_and_type_errors() {
        let src = r#"syntax = "proto3";
import "missing.proto";

message Bad {
  reserved 5 to 10;
  reserved "old";
  required string old = 5 [default = "x"];
  int32 dup = 5;
  int32 impl_tag = 19001;
  map<float, UnknownType> bad_map = 2;
}

enum Color {
  RED = 1;
  GREEN = 1;
}
"#;
        let ast = parser::parse(src);
        let cfg = PluginConfig::default();
        let imp = imports::resolve_imports(None, "/proj/bad.proto", &ast, &cfg);
        let analysis = symbols::analyze_file("/proj/bad.proto", src, &ast, &imp);
        let diags = check(src, &ast, &imp, &analysis, &cfg);
        let codes: Vec<&str> = diags.iter().filter_map(|d| d.code.as_deref()).collect();

        for expected in [
            "proto-unresolved-import",
            "proto-proto3-required",
            "proto-proto3-default",
            "proto-reserved-field-name",
            "proto-reserved-field-number",
            "proto-duplicate-field-number",
            "proto-invalid-field-number",
            "proto-invalid-map-key",
            "proto-enum-zero-first",
            "proto-duplicate-enum-value",
            "proto-unresolved-type",
        ] {
            assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
        }
    }
}
