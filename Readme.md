# Cucumber/Gherkin support for Zed

Zed extension adding Cucumber/Gherkin syntax highlighting and LSP support.

## Prerequisites

Install the language server globally with npm:

```bash
npm install -g @cucumber/language-server
```

> **Note:** `npm` is required (not bun/yarn/pnpm). The language server resolves tree-sitter WASM files via nested `node_modules` paths that only npm's global install layout provides.

## Features

- Gherkin Tree-Sitter Grammar (via [alistairstead/tree-sitter-gherkin](https://github.com/alistairstead/tree-sitter-gherkin), fork of [binhtddev/tree-sitter-gherkin](https://github.com/binhtddev/tree-sitter-gherkin))
  - Syntax highlighting with semantic step coloring (Given/When/Then)
  - Injections (docstring language detection)
  - Outline navigation
  - Full Gherkin spec: Feature, Scenario, Scenario Outline, Background, Examples, Rules, tags, data tables, docstrings
  - i18n keyword support

- LSP (via `@cucumber/language-server`)
  - Autocompletion for step definitions
  - Go-to-definition for steps
  - Configuration via `.zed/settings.json`:
    ```json
    {
      "lsp": {
        "cucumber": {
          "settings": {
            "features": ["features/**/*.feature"],
            "glue": ["steps/**/*.ts"]
          }
        }
      }
    }
    ```

## Flutter BDD (bdd_widget_test)

Optional second language server for Flutter projects that use
[`bdd_widget_test`](https://pub.dev/packages/bdd_widget_test). It is **opt-in**:
the Cucumber server above keeps working exactly as before unless you enable it.

Enable it per language in `~/.config/zed/settings.json`:

```json
{
  "languages": {
    "Gherkin": { "language_servers": ["flutter-bdd"] }
  }
}
```

The server is a native Rust binary (`flutter-bdd-lsp`), downloaded on first use
for macOS (arm64/x86_64), Linux (arm64/x86_64) and Windows (x86_64) from
[lynicis/zed-extension-cucumber releases](https://github.com/lynicis/zed-extension-cucumber/releases).

### Features

| Feature                                                | Supported |
| ------------------------------------------------------ | --------- |
| Unresolved-step diagnostics                            | ✅        |
| Go to definition (step → step `.dart` + function line) | ✅        |
| "Create step file" quick-fix (scaffolds the file)      | ✅        |
| Document links on steps                                | ❌ Zed has no document-link support ([zed#33587](https://github.com/zed-industries/zed/issues/33587)) — go-to-definition covers it |
| Syntax highlighting / outline / indents                 | ✅ (existing Gherkin grammar) |

There is no "Rebuild step index" command: the index is rebuilt whenever a
`.feature` file is opened or saved.

### Settings

Zed passes `lsp.flutter-bdd.settings` to the server. The keys match the VS Code
extension's `bddWidgetTestHelper.*` settings:

```jsonc
{
  "lsp": {
    "flutter-bdd": {
      "settings": {
        "stepFolderName": "./step",
        "relativeToTestFolder": true,
        "externalSteps": [],
        "showUnresolvedStepWarnings": true
      }
    }
  }
}
```

`bdd_options.yaml` / `build.yaml` options still take precedence over these
settings, exactly as in the VS Code extension.

To use a local build instead of the downloaded binary:

```jsonc
{
  "lsp": {
    "flutter-bdd": {
      "binary": { "path": "/path/to/flutter-bdd-lsp" }
    }
  }
}
```

> **Conflict:** both language servers register the **Gherkin** language, and so
> does [`flutter-bdd-zed`](https://github.com/lynicis/flutter-bdd-zed) — the
> standalone extension for the same Flutter step files. Install only one of
> them, so Gherkin is registered once.
