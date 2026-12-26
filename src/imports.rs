//! Import path resolution, buf.yaml root detection, well-known types, and transitive loading.

use crate::config::PluginConfig;
use crate::parser::{self, ImportModifier, ProtoFile};
use openidea_plugin::host::Project;
use std::collections::{HashMap, HashSet};

const MAX_IMPORTED_FILES: usize = 64;
const COMMON_PROTO_ROOTS: &[&str] = &["proto", "protos", "api", "third_party", "include"];

/// Minimal project filesystem interface so import resolution can be unit-tested cleanly.
pub trait ProjectFiles {
    fn root(&self) -> Option<String>;
    fn exists(&self, path: &str) -> bool;
    fn read_file(&self, path: &str) -> Option<String>;
}

impl ProjectFiles for Project {
    fn root(&self) -> Option<String> {
        self.root().ok()
    }

    fn exists(&self, path: &str) -> bool {
        self.exists(path).unwrap_or(false)
    }

    fn read_file(&self, path: &str) -> Option<String> {
        self.read_file(path).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportResolution {
    /// Resolved to an absolute file path inside the open project.
    File(String),
    /// Recognized standard `google/protobuf/*.proto` import without a local copy.
    WellKnown,
    /// Could not be located in any configured or auto-detected import root.
    Missing,
}

#[derive(Clone, Debug)]
pub struct LoadedImport {
    pub path: String,
    pub text: String,
    pub ast: ProtoFile,
}

#[derive(Clone, Debug, Default)]
pub struct ImportContext {
    /// Resolution result for each `import` in the entry document, indexed in declaration order.
    pub resolutions: Vec<ImportResolution>,
    /// Reachable imported `.proto` files (direct imports plus transitive `import public`).
    pub files: Vec<LoadedImport>,
    /// Recognized well-known proto imports reachable from the entry file.
    pub well_known_imports: HashSet<String>,
    /// Whether any direct import failed to resolve (used to soften cascading type errors).
    pub has_unresolved_imports: bool,
}

pub fn resolve_imports(
    project: Option<&dyn ProjectFiles>,
    current_path: &str,
    entry_ast: &ProtoFile,
    config: &PluginConfig,
) -> ImportContext {
    let mut ctx = ImportContext::default();
    let roots = collect_search_roots(project, current_path, config);

    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(normalize_path(current_path));

    let mut parsed_cache: HashMap<String, LoadedImport> = HashMap::new();
    let mut public_queue: Vec<(String, Vec<(String, bool)>)> = Vec::new();

    for imp in &entry_ast.imports {
        let res = resolve_one(project, &roots, &imp.path.value, config);
        match &res {
            ImportResolution::File(abs) => {
                let norm = normalize_path(abs);
                if visited.insert(norm.clone()) && ctx.files.len() < MAX_IMPORTED_FILES {
                    if let Some(loaded) = load_file(project, abs, &mut parsed_cache) {
                        let next_public: Vec<(String, bool)> = loaded
                            .ast
                            .imports
                            .iter()
                            .filter(|sub| sub.modifier.is_some_and(|(m, _)| m == ImportModifier::Public))
                            .map(|sub| (sub.path.value.clone(), true))
                            .collect();
                        public_queue.push((loaded.path.clone(), next_public));
                        ctx.files.push(loaded);
                    }
                }
            }
            ImportResolution::WellKnown => {
                ctx.well_known_imports.insert(imp.path.value.clone());
            }
            ImportResolution::Missing => {
                ctx.has_unresolved_imports = true;
            }
        }
        ctx.resolutions.push(res);
    }

    // Follow transitive `import public` statements.
    let mut idx = 0;
    while idx < public_queue.len() && ctx.files.len() < MAX_IMPORTED_FILES {
        let (owner_path, subs) = public_queue[idx].clone();
        idx += 1;
        let sub_roots = collect_search_roots(project, &owner_path, config);
        for (sub_import, _) in subs {
            if ctx.files.len() >= MAX_IMPORTED_FILES {
                break;
            }
            match resolve_one(project, &sub_roots, &sub_import, config) {
                ImportResolution::File(abs) => {
                    let norm = normalize_path(&abs);
                    if visited.insert(norm)
                        && let Some(loaded) = load_file(project, &abs, &mut parsed_cache)
                    {
                        let deeper: Vec<(String, bool)> = loaded
                            .ast
                            .imports
                            .iter()
                            .filter(|sub| sub.modifier.is_some_and(|(m, _)| m == ImportModifier::Public))
                            .map(|sub| (sub.path.value.clone(), true))
                            .collect();
                        if !deeper.is_empty() {
                            public_queue.push((loaded.path.clone(), deeper));
                        }
                        ctx.files.push(loaded);
                    }
                }
                ImportResolution::WellKnown => {
                    ctx.well_known_imports.insert(sub_import);
                }
                ImportResolution::Missing => {}
            }
        }
    }

    ctx
}

fn load_file(
    project: Option<&dyn ProjectFiles>,
    abs_path: &str,
    cache: &mut HashMap<String, LoadedImport>,
) -> Option<LoadedImport> {
    if let Some(hit) = cache.get(abs_path) {
        return Some(hit.clone());
    }
    let text = project?.read_file(abs_path)?;
    let ast = parser::parse(&text);
    let loaded = LoadedImport { path: abs_path.to_owned(), text, ast };
    cache.insert(abs_path.to_owned(), loaded.clone());
    Some(loaded)
}

fn resolve_one(
    project: Option<&dyn ProjectFiles>,
    roots: &[String],
    import_path: &str,
    config: &PluginConfig,
) -> ImportResolution {
    let trimmed = import_path.trim();
    if trimmed.is_empty() {
        return ImportResolution::Missing;
    }
    if let Some(proj) = project {
        for root in roots {
            let candidate = join_clean(root, trimmed);
            if proj.exists(&candidate) {
                return ImportResolution::File(candidate);
            }
        }
        // Fallback: common proto root folders if auto-detection is enabled.
        if config.auto_detect_roots
            && let Some(proj_root) = proj.root()
        {
            for common in COMMON_PROTO_ROOTS {
                let candidate = join_clean(&join_clean(&proj_root, common), trimmed);
                if proj.exists(&candidate) {
                    return ImportResolution::File(candidate);
                }
            }
        }
    }
    if config.allow_well_known_imports && is_well_known_import(trimmed) {
        return ImportResolution::WellKnown;
    }
    ImportResolution::Missing
}

fn collect_search_roots(
    project: Option<&dyn ProjectFiles>,
    current_path: &str,
    config: &PluginConfig,
) -> Vec<String> {
    let mut roots = Vec::new();
    let proj_root = project.and_then(|p| p.root());

    // 1. Explicit user-configured import paths (highest priority).
    for raw in &config.import_paths {
        let expanded = if is_absolute_path(raw) {
            normalize_path(raw)
        } else if let Some(root) = &proj_root {
            join_clean(root, raw)
        } else {
            normalize_path(raw)
        };
        push_unique(&mut roots, expanded);
    }

    if !config.auto_detect_roots {
        return roots;
    }

    // 2. Project root.
    if let Some(root) = &proj_root {
        push_unique(&mut roots, normalize_path(root));
    }

    // 3. Current file's parent directory.
    if let Some(parent) = parent_dir(current_path) {
        push_unique(&mut roots, parent);
    }

    // 4. Roots declared in `buf.yaml` or `buf.work.yaml` at the project root.
    if let (Some(proj), Some(root)) = (project, &proj_root) {
        for yaml_name in ["buf.yaml", "buf.work.yaml"] {
            let yaml_path = join_clean(root, yaml_name);
            if let Some(content) = proj.read_file(&yaml_path) {
                for rel in extract_buf_roots(&content) {
                    push_unique(&mut roots, join_clean(root, &rel));
                }
            }
        }
    }

    roots
}

/// Lightweight parser for `path:` / `roots:` / `directories:` entries inside `buf.yaml` or `buf.work.yaml`.
fn extract_buf_roots(yaml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_list_section = false;
    for raw_line in yaml.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("path:").or_else(|| line.strip_prefix("- path:")) {
            let val = strip_yaml_quotes(rest.trim());
            if !val.is_empty() {
                out.push(val);
            }
            in_list_section = false;
            continue;
        }
        if line == "roots:" || line == "directories:" {
            in_list_section = true;
            continue;
        }
        if in_list_section {
            if let Some(item) = line.strip_prefix('-') {
                let val = strip_yaml_quotes(item.trim());
                if !val.is_empty() {
                    out.push(val);
                }
            } else if !raw_line.starts_with(' ') && !raw_line.starts_with('\t') {
                in_list_section = false;
            }
        }
    }
    out
}

fn strip_yaml_quotes(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        s[1..s.len() - 1].to_owned()
    } else {
        s.to_owned()
    }
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}

pub fn is_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.starts_with(b"/")
        || bytes.starts_with(b"\\")
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\'))
}

pub fn normalize_path(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let has_leading_slash = unified.starts_with('/');
    let mut prefix = String::new();
    let rest = if unified.len() >= 2 && unified.as_bytes()[0].is_ascii_alphabetic() && unified.as_bytes()[1] == b':' {
        prefix.push_str(&unified[..2]);
        &unified[2..]
    } else {
        &unified
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = parts.last()
                    && last != ".."
                {
                    parts.pop();
                } else if !has_leading_slash && prefix.is_empty() {
                    parts.push("..");
                }
            }
            _ => parts.push(seg),
        }
    }
    let joined = parts.join("/");
    if !prefix.is_empty() {
        format!("{prefix}/{joined}")
    } else if has_leading_slash {
        format!("/{joined}")
    } else {
        joined
    }
}

pub fn join_clean(base: &str, rel: &str) -> String {
    if is_absolute_path(rel) {
        return normalize_path(rel);
    }
    let base = base.trim_end_matches(['/', '\\']);
    if base.is_empty() {
        normalize_path(rel)
    } else {
        normalize_path(&format!("{base}/{rel}"))
    }
}

fn parent_dir(path: &str) -> Option<String> {
    let norm = normalize_path(path);
    let idx = norm.rfind('/')?;
    if idx == 0 {
        Some("/".into())
    } else {
        Some(norm[..idx].to_owned())
    }
}

pub fn is_well_known_import(path: &str) -> bool {
    matches!(
        path,
        "google/protobuf/any.proto"
            | "google/protobuf/api.proto"
            | "google/protobuf/compiler/plugin.proto"
            | "google/protobuf/cpp_features.proto"
            | "google/protobuf/descriptor.proto"
            | "google/protobuf/duration.proto"
            | "google/protobuf/empty.proto"
            | "google/protobuf/field_mask.proto"
            | "google/protobuf/java_features.proto"
            | "google/protobuf/source_context.proto"
            | "google/protobuf/struct.proto"
            | "google/protobuf/timestamp.proto"
            | "google/protobuf/type.proto"
            | "google/protobuf/wrappers.proto"
    )
}

/// Returns `(fqn, is_enum)` entries for standard `google.protobuf` well-known types.
pub fn well_known_types_for_import(import_path: &str) -> &'static [(&'static str, bool)] {
    match import_path {
        "google/protobuf/any.proto" => &[("google.protobuf.Any", false)],
        "google/protobuf/api.proto" => &[
            ("google.protobuf.Api", false),
            ("google.protobuf.Method", false),
            ("google.protobuf.Mixin", false),
        ],
        "google/protobuf/descriptor.proto" => &[
            ("google.protobuf.FileDescriptorSet", false),
            ("google.protobuf.FileDescriptorProto", false),
            ("google.protobuf.DescriptorProto", false),
            ("google.protobuf.FieldDescriptorProto", false),
            ("google.protobuf.OneofDescriptorProto", false),
            ("google.protobuf.EnumDescriptorProto", false),
            ("google.protobuf.EnumValueDescriptorProto", false),
            ("google.protobuf.ServiceDescriptorProto", false),
            ("google.protobuf.MethodDescriptorProto", false),
            ("google.protobuf.FileOptions", false),
            ("google.protobuf.MessageOptions", false),
            ("google.protobuf.FieldOptions", false),
            ("google.protobuf.OneofOptions", false),
            ("google.protobuf.EnumOptions", false),
            ("google.protobuf.EnumValueOptions", false),
            ("google.protobuf.ServiceOptions", false),
            ("google.protobuf.MethodOptions", false),
            ("google.protobuf.UninterpretedOption", false),
            ("google.protobuf.FeatureSet", false),
            ("google.protobuf.SourceCodeInfo", false),
            ("google.protobuf.GeneratedCodeInfo", false),
            ("google.protobuf.Edition", true),
        ],
        "google/protobuf/duration.proto" => &[("google.protobuf.Duration", false)],
        "google/protobuf/empty.proto" => &[("google.protobuf.Empty", false)],
        "google/protobuf/field_mask.proto" => &[("google.protobuf.FieldMask", false)],
        "google/protobuf/source_context.proto" => &[("google.protobuf.SourceContext", false)],
        "google/protobuf/struct.proto" => &[
            ("google.protobuf.Struct", false),
            ("google.protobuf.Value", false),
            ("google.protobuf.ListValue", false),
            ("google.protobuf.NullValue", true),
        ],
        "google/protobuf/timestamp.proto" => &[("google.protobuf.Timestamp", false)],
        "google/protobuf/type.proto" => &[
            ("google.protobuf.Type", false),
            ("google.protobuf.Field", false),
            ("google.protobuf.Enum", false),
            ("google.protobuf.EnumValue", false),
            ("google.protobuf.Option", false),
            ("google.protobuf.Syntax", true),
        ],
        "google/protobuf/wrappers.proto" => &[
            ("google.protobuf.DoubleValue", false),
            ("google.protobuf.FloatValue", false),
            ("google.protobuf.Int64Value", false),
            ("google.protobuf.UInt64Value", false),
            ("google.protobuf.Int32Value", false),
            ("google.protobuf.UInt32Value", false),
            ("google.protobuf.BoolValue", false),
            ("google.protobuf.StringValue", false),
            ("google.protobuf.BytesValue", false),
        ],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemProject {
        root: String,
        files: HashMap<String, String>,
    }

    impl ProjectFiles for MemProject {
        fn root(&self) -> Option<String> {
            Some(self.root.clone())
        }
        fn exists(&self, path: &str) -> bool {
            self.files.contains_key(&normalize_path(path))
        }
        fn read_file(&self, path: &str) -> Option<String> {
            self.files.get(&normalize_path(path)).cloned()
        }
    }

    #[test]
    fn resolves_configured_import_paths_buf_roots_and_transitive_public() {
        let mut files = HashMap::new();
        files.insert(
            "/work/third_party/common/base.proto".into(),
            "syntax = \"proto3\";\npackage common;\nmessage Base { string id = 1; }\n".into(),
        );
        files.insert(
            "/work/protos/shared.proto".into(),
            "syntax = \"proto3\";\npackage shared;\nimport public \"common/base.proto\";\nmessage Shared {}\n".into(),
        );
        files.insert("/work/buf.yaml".into(), "version: v2\nmodules:\n  - path: protos\n".into());
        let proj = MemProject { root: "/work".into(), files };

        let entry_src = r#"
syntax = "proto3";
import "shared.proto";
import "google/protobuf/timestamp.proto";
import "missing/nope.proto";
"#;
        let entry = parser::parse(entry_src);
        let cfg = PluginConfig { import_paths: vec!["third_party".into()], ..PluginConfig::default() };
        let ctx = resolve_imports(Some(&proj), "/work/app/service.proto", &entry, &cfg);

        assert_eq!(
            ctx.resolutions,
            vec![
                ImportResolution::File("/work/protos/shared.proto".into()),
                ImportResolution::WellKnown,
                ImportResolution::Missing,
            ]
        );
        assert!(ctx.has_unresolved_imports);
        assert_eq!(ctx.files.len(), 2);
        assert!(ctx.well_known_imports.contains("google/protobuf/timestamp.proto"));
    }
}
