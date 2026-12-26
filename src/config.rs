//! Reads plugin settings configured under Settings › Plugins › Protocol Buffers.

use openidea_plugin::host;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginConfig {
    pub import_paths: Vec<String>,
    pub auto_detect_roots: bool,
    pub allow_well_known_imports: bool,
    pub enable_diagnostics: bool,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            import_paths: Vec::new(),
            auto_detect_roots: true,
            allow_well_known_imports: true,
            enable_diagnostics: true,
        }
    }
}

impl PluginConfig {
    pub fn load() -> Self {
        let import_paths = host::setting("importPaths")
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        Self {
            import_paths,
            auto_detect_roots: host::setting_bool("autoDetectRoots").unwrap_or(true),
            allow_well_known_imports: host::setting_bool("allowWellKnownImports").unwrap_or(true),
            enable_diagnostics: host::setting_bool("enableDiagnostics").unwrap_or(true),
        }
    }
}
