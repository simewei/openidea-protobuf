//! Protocol Buffers (.proto) plugin for OpenIDEA.
//!
//! Provides semantic highlighting, configurable import path resolution and navigation,
//! scoped cross-file go-to-definition and find usages, and real-time diagnostics
//! directly in WebAssembly without requiring an external language server.

mod config;
mod diagnostics;
mod imports;
mod lexer;
mod parser;
mod semantic;
mod span;
mod symbols;

use config::PluginConfig;
use imports::{ImportResolution, ProjectFiles};
use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::indexing::{self, DocumentIndexer, Edges};
use openidea_plugin::language_features::{DocumentLink, Highlight, LanguageFeatures};
use openidea_plugin::providers::{self, Providers};
use openidea_plugin::semantic_tokens::{SemanticToken, SemanticTokens};
use openidea_plugin::{Diagnostic, Error, Invocation, Location, Plugin, Position, host, register_plugin};
use span::LineIndex;

#[derive(Default)]
pub struct ProtobufPlugin;

impl Plugin for ProtobufPlugin {
    fn run_command(&mut self, id: &str, _ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        Err(Error::Invalid(format!("unknown command {id}")))
    }
}

struct AnalyzedDoc {
    ast: parser::ProtoFile,
    imports_ctx: imports::ImportContext,
    analysis: symbols::FileAnalysis,
    config: PluginConfig,
}

fn analyze(path: &str, text: &str) -> AnalyzedDoc {
    let config = PluginConfig::load();
    let ast = parser::parse(text);
    let project = host::project_of(path);
    let project_ref: Option<&dyn ProjectFiles> = project.as_ref().map(|p| p as &dyn ProjectFiles);
    let imports_ctx = imports::resolve_imports(project_ref, path, &ast, &config);
    let analysis = symbols::analyze_file(path, text, &ast, &imports_ctx);
    AnalyzedDoc { ast, imports_ctx, analysis, config }
}

impl SemanticTokens for ProtobufPlugin {
    fn semantic_tokens(&mut self, doc: &providers::Document) -> Vec<SemanticToken> {
        let analyzed = analyze(&doc.path, &doc.text);
        semantic::build_semantic_tokens(&doc.text, &analyzed.ast, &analyzed.analysis)
    }
}

impl DocumentIndexer for ProtobufPlugin {
    fn index(&mut self, doc: &indexing::Document) -> Edges {
        let analyzed = analyze(&doc.path, &doc.text);
        symbols::build_index_edges(&doc.text, &analyzed.analysis)
    }
}

impl DiagnosticsProvider for ProtobufPlugin {
    fn diagnostics(&mut self, doc: &providers::Document) -> Vec<Diagnostic> {
        let analyzed = analyze(&doc.path, &doc.text);
        diagnostics::check(&doc.text, &analyzed.ast, &analyzed.imports_ctx, &analyzed.analysis, &analyzed.config)
    }
}

impl Providers for ProtobufPlugin {
    fn definition(&mut self, doc: &providers::Document, at: Position) -> Vec<Location> {
        let analyzed = analyze(&doc.path, &doc.text);
        symbols::definition_at(&doc.text, &analyzed.ast, &analyzed.imports_ctx, &analyzed.analysis, at)
    }
}

impl LanguageFeatures for ProtobufPlugin {
    fn document_links(&mut self, doc: &providers::Document) -> Vec<DocumentLink> {
        let analyzed = analyze(&doc.path, &doc.text);
        let lines = LineIndex::new(&doc.text);
        let mut links = Vec::new();
        for (idx, imp) in analyzed.ast.imports.iter().enumerate() {
            if let Some(ImportResolution::File(abs_path)) = analyzed.imports_ctx.resolutions.get(idx) {
                let span = if imp.path.inner_span.is_empty() { imp.path.span } else { imp.path.inner_span };
                links.push(DocumentLink { range: lines.range(&doc.text, span), target: abs_path.clone() });
            }
        }
        links
    }

    fn document_highlights(&mut self, doc: &providers::Document, at: Position) -> Vec<Highlight> {
        let analyzed = analyze(&doc.path, &doc.text);
        symbols::document_highlights_at(&doc.text, &analyzed.analysis, at)
            .into_iter()
            .map(|(range, kind)| Highlight { range, kind: kind.into() })
            .collect()
    }
}

register_plugin!(
    ProtobufPlugin,
    semantic_tokens,
    indexing,
    diagnostics,
    providers,
    language_features,
);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn end_to_end_highlighting_links_definition_indexing_and_diagnostics() {
        let mock = MockHost::install();
        mock.set_setting("importPaths", "[\"third_party\"]");
        mock.add_project("/work");
        mock.add_file(
            "/work/third_party/common/types.proto",
            "syntax = \"proto3\";\npackage common;\nmessage Timestamped {\n  int64 ts = 1;\n}\n",
        );

        let entry_src = r#"syntax = "proto3";
package app.v1;

import "common/types.proto";
import "google/protobuf/empty.proto";

message Event {
  common.Timestamped meta = 1;
  google.protobuf.Empty payload = 2;
}
"#;
        mock.open_editor("/work/app/event.proto", "proto", entry_src, &[]);
        let doc = mock.provider_document().expect("open editor document");
        let mut plugin = ProtobufPlugin;

        // 1. Diagnostics: zero errors when import path and well-known type resolve.
        let diags = plugin.diagnostics(&doc);
        assert!(diags.is_empty(), "{diags:?}");

        // 2. Document links: `common/types.proto` links to the resolved file.
        let links = plugin.document_links(&doc);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "/work/third_party/common/types.proto");

        // 3. Go to definition on `Timestamped` jumps to `common/types.proto`.
        let lines = LineIndex::new(entry_src);
        let ts_pos = lines.position(entry_src, entry_src.find("Timestamped").unwrap());
        let defs = plugin.definition(&doc, ts_pos);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, "/work/third_party/common/types.proto");

        // 4. Document indexer publishes scoped definition & cross-file reference keys.
        let edges = plugin.index(&indexing::Document {
            path: doc.path.clone(),
            text: doc.text.clone(),
            symbols: Vec::new(),
        });
        assert!(edges.definitions.iter().any(|a| a.key == "proto:type:app.v1.Event"));
        assert!(edges.references.iter().any(|a| a.key == "proto:type:common.Timestamped"));

        // 5. Semantic tokens cover package, message, field, well-known type, and imported type.
        let tokens = plugin.semantic_tokens(&doc);
        assert!(!tokens.is_empty());
    }
}
