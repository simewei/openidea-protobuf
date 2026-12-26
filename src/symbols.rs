//! Scoped symbol table, cross-file type resolution, document indexing, and navigation targets.

use crate::imports::{self, ImportContext};
use crate::parser::{
    EnumDecl, ExtendDecl, FieldDecl, FieldKind, IdentPart, MessageDecl, OptionDecl, OptionNamePart, OptionValue,
    ProtoFile, RpcDecl, ServiceDecl, TypeRef,
};
use crate::span::{ByteSpan, LineIndex};
use openidea_plugin::indexing::{Anchor, Edges};
use openidea_plugin::{Location, Position, Range};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Message,
    Enum,
    Service,
    Field,
    Oneof,
    EnumValue,
    Rpc,
}

#[derive(Clone, Debug)]
pub struct SymbolDef {
    pub fqn: String,
    pub key: String,
    pub kind: SymbolKind,
    pub deprecated: bool,
    pub is_well_known: bool,
    pub file_path: String,
    pub name_span: ByteSpan,
    pub range: Range,
}

#[derive(Clone, Debug)]
pub struct ResolvedSegment {
    pub span: ByteSpan,
    pub target_fqn: String,
    pub target_key: String,
    pub target_kind: SymbolKind,
    pub target_deprecated: bool,
    pub target_well_known: bool,
    pub target_location: Option<Location>,
}

#[derive(Clone, Debug)]
pub struct NamespaceSegment {
    pub span: ByteSpan,
}

#[derive(Clone, Debug)]
pub struct UnresolvedTypeRef {
    pub ty: TypeRef,
}

#[derive(Clone, Debug, Default)]
pub struct FileAnalysis {
    /// Definitions declared in the entry document.
    pub local_defs: Vec<SymbolDef>,
    /// Resolved symbol reference segments in the entry document (types, nested prefixes, enum values).
    pub references: Vec<ResolvedSegment>,
    /// Package/namespace segments inside qualified type references (for semantic highlighting).
    pub namespace_segments: Vec<NamespaceSegment>,
    /// Type references that failed to resolve in the entry document + imports.
    pub unresolved_types: Vec<UnresolvedTypeRef>,
}

/// Builds the full symbol analysis for `entry_path` using its parsed AST and resolved imports.
pub fn analyze_file(
    entry_path: &str,
    entry_text: &str,
    entry_ast: &ProtoFile,
    imports_ctx: &ImportContext,
) -> FileAnalysis {
    let entry_lines = LineIndex::new(entry_text);
    let mut table = SymbolTable::default();

    // 1. Register definitions from entry file first (and collect local definitions).
    let mut local_defs = Vec::new();
    collect_file_defs(entry_path, entry_text, &entry_lines, entry_ast, &mut table, Some(&mut local_defs));

    // 2. Register definitions from reachable imported files.
    for loaded in &imports_ctx.files {
        let lines = LineIndex::new(&loaded.text);
        collect_file_defs(&loaded.path, &loaded.text, &lines, &loaded.ast, &mut table, None);
    }

    // 3. Register well-known `google.protobuf.*` types for imported standard protos.
    for wkt_import in &imports_ctx.well_known_imports {
        for &(fqn, is_enum) in imports::well_known_types_for_import(wkt_import) {
            table.types.entry(fqn.to_owned()).or_insert_with(|| SymbolDef {
                fqn: fqn.to_owned(),
                key: type_key(fqn),
                kind: if is_enum { SymbolKind::Enum } else { SymbolKind::Message },
                deprecated: false,
                is_well_known: true,
                file_path: String::new(),
                name_span: ByteSpan::default(),
                range: Range::default(),
            });
        }
    }

    // 4. Resolve every reference inside the entry file against the scoped symbol table.
    let mut analysis = FileAnalysis { local_defs, ..FileAnalysis::default() };
    let root_scope = package_scope(entry_ast);
    resolve_file_refs(entry_ast, &root_scope, &table, &mut analysis);
    analysis
}

/// Produces the `DocumentIndexer` edges for a single `.proto` file.
pub fn build_index_edges(text: &str, analysis: &FileAnalysis) -> Edges {
    let lines = LineIndex::new(text);
    let mut edges = Edges::default();

    for def in &analysis.local_defs {
        if !def.name_span.is_empty() {
            edges.definitions.push(Anchor { key: def.key.clone(), range: lines.range(text, def.name_span) });
        }
    }

    for r in &analysis.references {
        if !r.span.is_empty() && !r.target_well_known {
            edges.references.push(Anchor { key: r.target_key.clone(), range: lines.range(text, r.span) });
        }
    }

    edges
}

/// Finds exact definition targets at `pos` inside the entry document (handles imports and symbols).
pub fn definition_at(
    text: &str,
    ast: &ProtoFile,
    imports_ctx: &ImportContext,
    analysis: &FileAnalysis,
    pos: Position,
) -> Vec<Location> {
    let lines = LineIndex::new(text);
    let Some(offset) = lines.offset(text, pos) else {
        return Vec::new();
    };

    // 1. Caret on an `import "..."` literal opens the resolved target `.proto`.
    for (idx, imp) in ast.imports.iter().enumerate() {
        if imp.path.span.contains_inclusive(offset)
            && let Some(imports::ImportResolution::File(abs)) = imports_ctx.resolutions.get(idx)
        {
            return vec![Location { path: abs.clone(), range: Range::new(Position::new(0, 0), Position::new(0, 0)) }];
        }
    }

    // 2. Caret on a resolved type or enum value reference.
    for r in &analysis.references {
        if r.span.contains_inclusive(offset)
            && let Some(loc) = &r.target_location
        {
            return vec![loc.clone()];
        }
    }

    // 3. Caret directly on a local definition returns itself so navigation stays consistent.
    for def in &analysis.local_defs {
        if def.name_span.contains_inclusive(offset) {
            return vec![Location { path: def.file_path.clone(), range: def.range }];
        }
    }

    Vec::new()
}

/// Returns all occurrences (definitions + references) of the symbol at `pos` in the current document.
pub fn document_highlights_at(text: &str, analysis: &FileAnalysis, pos: Position) -> Vec<(Range, &'static str)> {
    let lines = LineIndex::new(text);
    let Some(offset) = lines.offset(text, pos) else {
        return Vec::new();
    };

    let mut target_key: Option<&str> = None;
    for def in &analysis.local_defs {
        if def.name_span.contains_inclusive(offset) {
            target_key = Some(&def.key);
            break;
        }
    }
    if target_key.is_none() {
        for r in &analysis.references {
            if r.span.contains_inclusive(offset) {
                target_key = Some(&r.target_key);
                break;
            }
        }
    }
    let Some(key) = target_key else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for def in &analysis.local_defs {
        if def.key == key {
            out.push((lines.range(text, def.name_span), "write"));
        }
    }
    for r in &analysis.references {
        if r.target_key == key {
            out.push((lines.range(text, r.span), "read"));
        }
    }
    out
}

pub fn type_key(fqn: &str) -> String {
    format!("proto:type:{fqn}")
}

pub fn field_key(parent_fqn: &str, field: &str) -> String {
    format!("proto:field:{parent_fqn}#{field}")
}

pub fn oneof_key(parent_fqn: &str, oneof: &str) -> String {
    format!("proto:oneof:{parent_fqn}#{oneof}")
}

pub fn enum_value_key(enum_fqn: &str, val: &str) -> String {
    format!("proto:enum_value:{enum_fqn}#{val}")
}

pub fn rpc_key(service_fqn: &str, rpc: &str) -> String {
    format!("proto:rpc:{service_fqn}#{rpc}")
}

#[derive(Default)]
struct SymbolTable {
    /// FQN -> Message / Enum / Service definition.
    types: HashMap<String, SymbolDef>,
    /// Enum FQN -> (value name -> EnumValue definition).
    enum_values: HashMap<String, HashMap<String, SymbolDef>>,
}

impl SymbolTable {
    /// Resolves a protobuf type reference from `scope` following standard innermost-to-outermost rules.
    fn resolve_type(&self, ty: &TypeRef, scope: &[String]) -> Option<&SymbolDef> {
        let joined = ty.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(".");
        if ty.leading_dot {
            return self.types.get(&joined);
        }
        for depth in (0..=scope.len()).rev() {
            let candidate = if depth == 0 {
                joined.clone()
            } else {
                format!("{}.{joined}", scope[..depth].join("."))
            };
            if let Some(def) = self.types.get(&candidate) {
                return Some(def);
            }
        }
        None
    }

    fn resolve_enum_value(&self, enum_fqn: &str, value_name: &str) -> Option<&SymbolDef> {
        self.enum_values.get(enum_fqn)?.get(value_name)
    }
}

fn package_scope(ast: &ProtoFile) -> Vec<String> {
    ast.package.as_ref().map(|p| p.parts.iter().map(|part| part.name.clone()).collect()).unwrap_or_default()
}

fn join_fqn(prefix: &[String], name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{}.{name}", prefix.join("."))
    }
}

fn collect_file_defs(
    file_path: &str,
    text: &str,
    lines: &LineIndex,
    ast: &ProtoFile,
    table: &mut SymbolTable,
    mut local_defs: Option<&mut Vec<SymbolDef>>,
) {
    let scope = package_scope(ast);
    for msg in &ast.messages {
        collect_message_defs(file_path, text, lines, msg, &scope, table, local_defs.as_deref_mut());
    }
    for en in &ast.enums {
        collect_enum_defs(file_path, text, lines, en, &scope, table, local_defs.as_deref_mut());
    }
    for svc in &ast.services {
        collect_service_defs(file_path, text, lines, svc, &scope, table, local_defs.as_deref_mut());
    }
}

fn collect_message_defs(
    file_path: &str,
    text: &str,
    lines: &LineIndex,
    msg: &MessageDecl,
    parent_scope: &[String],
    table: &mut SymbolTable,
    mut local_defs: Option<&mut Vec<SymbolDef>>,
) {
    let fqn = join_fqn(parent_scope, &msg.name.name);
    let def = SymbolDef {
        fqn: fqn.clone(),
        key: type_key(&fqn),
        kind: SymbolKind::Message,
        deprecated: msg.is_deprecated(),
        is_well_known: false,
        file_path: file_path.to_owned(),
        name_span: msg.name.span,
        range: lines.range(text, msg.name.span),
    };
    table.types.entry(fqn.clone()).or_insert_with(|| def.clone());
    if let Some(local) = local_defs.as_deref_mut() {
        local.push(def);
        for f in &msg.fields {
            local.push(SymbolDef {
                fqn: format!("{fqn}.{}", f.name.name),
                key: field_key(&fqn, &f.name.name),
                kind: SymbolKind::Field,
                deprecated: f.is_deprecated(),
                is_well_known: false,
                file_path: file_path.to_owned(),
                name_span: f.name.span,
                range: lines.range(text, f.name.span),
            });
        }
        for oneof in &msg.oneofs {
            local.push(SymbolDef {
                fqn: format!("{fqn}.{}", oneof.name.name),
                key: oneof_key(&fqn, &oneof.name.name),
                kind: SymbolKind::Oneof,
                deprecated: false,
                is_well_known: false,
                file_path: file_path.to_owned(),
                name_span: oneof.name.span,
                range: lines.range(text, oneof.name.span),
            });
            for f in &oneof.fields {
                local.push(SymbolDef {
                    fqn: format!("{fqn}.{}", f.name.name),
                    key: field_key(&fqn, &f.name.name),
                    kind: SymbolKind::Field,
                    deprecated: f.is_deprecated(),
                    is_well_known: false,
                    file_path: file_path.to_owned(),
                    name_span: f.name.span,
                    range: lines.range(text, f.name.span),
                });
            }
        }
    }

    let mut child_scope = parent_scope.to_vec();
    child_scope.push(msg.name.name.clone());
    for nested_msg in &msg.messages {
        collect_message_defs(file_path, text, lines, nested_msg, &child_scope, table, local_defs.as_deref_mut());
    }
    for nested_enum in &msg.enums {
        collect_enum_defs(file_path, text, lines, nested_enum, &child_scope, table, local_defs.as_deref_mut());
    }
}

fn collect_enum_defs(
    file_path: &str,
    text: &str,
    lines: &LineIndex,
    en: &EnumDecl,
    parent_scope: &[String],
    table: &mut SymbolTable,
    mut local_defs: Option<&mut Vec<SymbolDef>>,
) {
    let fqn = join_fqn(parent_scope, &en.name.name);
    let def = SymbolDef {
        fqn: fqn.clone(),
        key: type_key(&fqn),
        kind: SymbolKind::Enum,
        deprecated: en.is_deprecated(),
        is_well_known: false,
        file_path: file_path.to_owned(),
        name_span: en.name.span,
        range: lines.range(text, en.name.span),
    };
    table.types.entry(fqn.clone()).or_insert_with(|| def.clone());
    if let Some(local) = local_defs.as_deref_mut() {
        local.push(def);
    }

    let val_map = table.enum_values.entry(fqn.clone()).or_default();
    for v in &en.values {
        let v_def = SymbolDef {
            fqn: format!("{fqn}.{}", v.name.name),
            key: enum_value_key(&fqn, &v.name.name),
            kind: SymbolKind::EnumValue,
            deprecated: v.is_deprecated(),
            is_well_known: false,
            file_path: file_path.to_owned(),
            name_span: v.name.span,
            range: lines.range(text, v.name.span),
        };
        val_map.entry(v.name.name.clone()).or_insert_with(|| v_def.clone());
        if let Some(local) = local_defs.as_deref_mut() {
            local.push(v_def);
        }
    }
}

fn collect_service_defs(
    file_path: &str,
    text: &str,
    lines: &LineIndex,
    svc: &ServiceDecl,
    parent_scope: &[String],
    table: &mut SymbolTable,
    mut local_defs: Option<&mut Vec<SymbolDef>>,
) {
    let fqn = join_fqn(parent_scope, &svc.name.name);
    let def = SymbolDef {
        fqn: fqn.clone(),
        key: type_key(&fqn),
        kind: SymbolKind::Service,
        deprecated: svc.is_deprecated(),
        is_well_known: false,
        file_path: file_path.to_owned(),
        name_span: svc.name.span,
        range: lines.range(text, svc.name.span),
    };
    table.types.entry(fqn.clone()).or_insert_with(|| def.clone());
    if let Some(local) = local_defs.as_deref_mut() {
        local.push(def);
        for rpc in &svc.rpcs {
            local.push(SymbolDef {
                fqn: format!("{fqn}.{}", rpc.name.name),
                key: rpc_key(&fqn, &rpc.name.name),
                kind: SymbolKind::Rpc,
                deprecated: rpc.is_deprecated(),
                is_well_known: false,
                file_path: file_path.to_owned(),
                name_span: rpc.name.span,
                range: lines.range(text, rpc.name.span),
            });
        }
    }
}

fn resolve_file_refs(ast: &ProtoFile, scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    for msg in &ast.messages {
        resolve_message_refs(msg, scope, table, out);
    }
    for svc in &ast.services {
        for rpc in &svc.rpcs {
            resolve_rpc_refs(rpc, scope, table, out);
        }
    }
    for ext in &ast.extends {
        resolve_extend_refs(ext, scope, table, out);
    }
}

fn resolve_message_refs(msg: &MessageDecl, parent_scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    let mut scope = parent_scope.to_vec();
    scope.push(msg.name.name.clone());

    for field in &msg.fields {
        resolve_field_refs(field, &scope, table, out);
    }
    for oneof in &msg.oneofs {
        for field in &oneof.fields {
            resolve_field_refs(field, &scope, table, out);
        }
    }
    for nested_msg in &msg.messages {
        resolve_message_refs(nested_msg, &scope, table, out);
    }
    for ext in &msg.extends {
        resolve_extend_refs(ext, &scope, table, out);
    }
}

fn resolve_field_refs(field: &FieldDecl, scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    let mut resolved_field_enum: Option<String> = None;
    match &field.kind {
        FieldKind::Normal { ty } => {
            if let Some(def) = resolve_type_ref(ty, scope, table, out)
                && def.kind == SymbolKind::Enum
            {
                resolved_field_enum = Some(def.fqn.clone());
            }
        }
        FieldKind::Map { value_type, .. } => {
            resolve_type_ref(value_type, scope, table, out);
        }
        FieldKind::Group { .. } => {}
    }

    // Resolve `[default = ENUM_VALUE]` if the field type is an enum.
    for opt in &field.options {
        if opt.name.simple_name() == Some("default")
            && let Some(OptionValue::Ident(ident)) = &opt.value
            && let Some(enum_fqn) = &resolved_field_enum
            && let Some(val_def) = table.resolve_enum_value(enum_fqn, &ident.name)
        {
            out.references.push(make_resolved_segment(ident.span, val_def));
        }
        resolve_option_extensions(opt, scope, table, out);
    }
}

fn resolve_option_extensions(opt: &OptionDecl, scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    for part in &opt.name.parts {
        if let OptionNamePart::Extension(ext) = part {
            // Custom extension options may reference a message/extension type; resolve silently if known.
            if let Some(def) = table.resolve_type(ext, scope) {
                emit_qualified_segments(ext, def, table, out);
            }
        }
    }
}

fn resolve_rpc_refs(rpc: &RpcDecl, scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    if let Some(req) = &rpc.req_type {
        resolve_type_ref(req, scope, table, out);
    }
    if let Some(resp) = &rpc.resp_type {
        resolve_type_ref(resp, scope, table, out);
    }
}

fn resolve_extend_refs(ext: &ExtendDecl, scope: &[String], table: &SymbolTable, out: &mut FileAnalysis) {
    resolve_type_ref(&ext.target, scope, table, out);
    for field in &ext.fields {
        resolve_field_refs(field, scope, table, out);
    }
}

fn resolve_type_ref<'t>(
    ty: &TypeRef,
    scope: &[String],
    table: &'t SymbolTable,
    out: &mut FileAnalysis,
) -> Option<&'t SymbolDef> {
    if ty.is_scalar() || ty.parts.is_empty() {
        return None;
    }
    if let Some(def) = table.resolve_type(ty, scope) {
        emit_qualified_segments(ty, def, table, out);
        Some(def)
    } else {
        // Unresolved qualified type: still classify leading segments as namespace for clean coloring.
        if ty.parts.len() > 1 {
            for part in &ty.parts[..ty.parts.len() - 1] {
                out.namespace_segments.push(NamespaceSegment { span: part.span });
            }
        }
        out.unresolved_types.push(UnresolvedTypeRef { ty: ty.clone() });
        None
    }
}

/// Splits a resolved qualified type reference like `acme.v1.Outer.Inner` into
/// namespace prefix segments (`acme`, `v1`) and type segments (`Outer`, `Inner`).
fn emit_qualified_segments(ty: &TypeRef, final_def: &SymbolDef, table: &SymbolTable, out: &mut FileAnalysis) {
    let parts = &ty.parts;
    if parts.is_empty() {
        return;
    }
    let last_idx = parts.len() - 1;
    // Walk backwards from `final_def.fqn`, stripping one segment at a time.
    let mut cur_fqn: &str = &final_def.fqn;
    let mut resolved_prefixes: Vec<(usize, &SymbolDef)> = Vec::new();
    let mut ns_end_idx = last_idx;

    for idx in (0..last_idx).rev() {
        let Some(dot_pos) = cur_fqn.rfind('.') else {
            break;
        };
        cur_fqn = &cur_fqn[..dot_pos];
        if let Some(enclosing_def) = table.types.get(cur_fqn) {
            resolved_prefixes.push((idx, enclosing_def));
            ns_end_idx = idx;
        } else {
            break;
        }
    }

    for part in &parts[..ns_end_idx] {
        out.namespace_segments.push(NamespaceSegment { span: part.span });
    }
    for (idx, def) in resolved_prefixes.into_iter().rev() {
        out.references.push(make_resolved_segment(parts[idx].span, def));
    }
    out.references.push(make_resolved_segment(parts[last_idx].span, final_def));
}

fn make_resolved_segment(span: ByteSpan, def: &SymbolDef) -> ResolvedSegment {
    let target_location = if def.is_well_known || def.file_path.is_empty() {
        None
    } else {
        Some(Location { path: def.file_path.clone(), range: def.range })
    };
    ResolvedSegment {
        span,
        target_fqn: def.fqn.clone(),
        target_key: def.key.clone(),
        target_kind: def.kind,
        target_deprecated: def.deprecated,
        target_well_known: def.is_well_known,
        target_location,
    }
}

/// Finds an identifier part containing `offset`, used by tests and diagnostics.
#[allow(dead_code)]
pub fn ident_contains(part: &IdentPart, offset: usize) -> bool {
    part.span.contains_inclusive(offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PluginConfig;
    use crate::imports::ProjectFiles;
    use crate::parser;

    struct MemProject {
        root: String,
        files: HashMap<String, String>,
    }

    impl ProjectFiles for MemProject {
        fn root(&self) -> Option<String> {
            Some(self.root.clone())
        }
        fn exists(&self, path: &str) -> bool {
            self.files.contains_key(&imports::normalize_path(path))
        }
        fn read_file(&self, path: &str) -> Option<String> {
            self.files.get(&imports::normalize_path(path)).cloned()
        }
    }

    #[test]
    fn distinguishes_same_name_messages_across_packages_and_nested_scopes() {
        let mut files = HashMap::new();
        let v1_user = "syntax = \"proto3\";\npackage acme.v1;\nmessage User { string name = 1; }\n";
        let v2_user = "syntax = \"proto3\";\npackage acme.v2;\nmessage User { int64 uid = 1; }\n";
        files.insert("/proj/v1/user.proto".into(), v1_user.into());
        files.insert("/proj/v2/user.proto".into(), v2_user.into());
        let proj = MemProject { root: "/proj".into(), files };

        let order_src = r#"syntax = "proto3";
package acme.v1;
import "v1/user.proto";
import "v2/user.proto";

message Order {
  message Meta {
    enum State {
      STATE_UNSPECIFIED = 0;
      STATE_PAID = 1;
    }
  }
  User buyer = 1;
  acme.v2.User auditor = 2;
  Meta.State state = 3 [default = STATE_PAID];
}
"#;
        let ast = parser::parse(order_src);
        let imp = imports::resolve_imports(Some(&proj), "/proj/order.proto", &ast, &PluginConfig::default());
        let analysis = analyze_file("/proj/order.proto", order_src, &ast, &imp);

        assert!(analysis.unresolved_types.is_empty(), "{:?}", analysis.unresolved_types);
        let keys: Vec<&str> = analysis.references.iter().map(|r| r.target_key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "proto:type:acme.v1.User",
                "proto:type:acme.v2.User",
                "proto:type:acme.v1.Order.Meta",
                "proto:type:acme.v1.Order.Meta.State",
                "proto:enum_value:acme.v1.Order.Meta.State#STATE_PAID",
            ]
        );
        // `acme` and `v2` in `acme.v2.User` are namespace segments.
        assert_eq!(analysis.namespace_segments.len(), 2);

        // Definition on `acme.v2.User` jumps directly to `/proj/v2/user.proto`.
        let v2_pos = LineIndex::new(order_src).position(order_src, order_src.find("User auditor").unwrap());
        let locs = definition_at(order_src, &ast, &imp, &analysis, v2_pos);
        assert_eq!(locs.len(), 1);
        assert_eq!(locs[0].path, "/proj/v2/user.proto");
    }
}
