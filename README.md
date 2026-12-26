# Protocol Buffers for OpenIDEA

Standalone WebAssembly plugin (`simewei.protobuf`) that brings CLion-style Protocol Buffers (`.proto`) editing support to OpenIDEA and OpenIDEA MCPP Edition without requiring external language servers (`buf`, `protols`, or `protoc`).

## Features

- **Semantic Highlighting** — Colors `message`, `enum`, `service`, `rpc`, fields, `oneof`, enum values, `package` namespaces, scalar/well-known types, options, and strikethrough for `[deprecated = true]` symbols.
- **Configurable Import Paths & Navigation** — Configure extra import roots in **Settings › Plugins › Protocol Buffers** (`importPaths`). Also auto-detects the project root, current file directory, `buf.yaml` / `buf.work.yaml` roots, and standard `google/protobuf/*.proto` well-known imports. Ctrl/⌘-click or Go to Definition on any `import "..."` opens the target `.proto` file directly.
- **Scoped Go to Definition, Find Usages & Document Highlights** — Indexes `.proto` definitions and cross-file references by full package and nested message scope (`proto:type:<fqn>`), distinguishing same-name symbols in different packages and supporting multi-segment nested types (`Outer.Inner`).
- **Real-Time Diagnostics** — Checks syntax errors, unresolved/duplicate imports, duplicate or reserved field numbers and names, invalid field number ranges (`<= 0`, `19000..=19999`, `> 536870911`), invalid `map` key types, proto3 restrictions (`required`, `default`, enum starting at `0`), duplicate enum values without `allow_alias = true`, unresolved type references, and deprecated symbol usages.

## Settings

Open **Settings › Plugins › Protocol Buffers** (global or per-project):

| Setting | Default | Description |
| --- | --- | --- |
| `importPaths` | `[]` | Additional directories searched for `import "..."`, relative to the project root or absolute inside the project. |
| `autoDetectRoots` | `true` | Also search project root, current file directory, `buf.yaml` / `buf.work.yaml` roots, and common proto directories. |
| `allowWellKnownImports` | `true` | Recognize `google/protobuf/*.proto` standard imports and types without requiring local copies. |
| `enableDiagnostics` | `true` | Toggle real-time diagnostics while editing. |

## Build & Local Development

Requires Rust with the `wasm32-wasip2` target and `openidea-plugin`:

```sh
cargo test
openidea-plugin build
openidea-plugin link
```

## License

Apache-2.0
