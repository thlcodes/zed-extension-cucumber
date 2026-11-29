use std::{env, fs};

use zed::lsp::{Completion, Symbol};
use zed::settings::LspSettings;
use zed::{CodeLabel, CodeLabelSpan, Worktree};
use zed_extension_api as zed;

struct CucumberExtension {
    did_find_server: bool,
    did_find_flutter_bdd_server: bool,
}

const SERVER_BINARY: &str = "cucumber-language-server";

/// Opt-in second language server for `bdd_widget_test` feature files.
const FLUTTER_BDD_SERVER_ID: &str = "flutter-bdd";
/// Repo whose `flutter-bdd-lsp-v*` releases carry the prebuilt server binaries.
const FLUTTER_BDD_RELEASE_REPO: &str = "lynicis/zed-extension-cucumber";

const SERVER_PATH: &str = "node_modules/@cucumber/language-server/bin/cucumber-language-server.cjs";

/// Starts the server the way its bin does, but with the grammar `.wasm` files
/// taken from the hoisted `node_modules/@cucumber/language-service/dist`.
/// The bin looks for them under `language-server/node_modules/...`, which npm
/// does not create, so every glue file failed to parse and every step was
/// reported as undefined (#12).
const SERVER_LAUNCHER: &str = r#"
const modules = process.argv[1];
const { startStandaloneServer } = require(modules + "/@cucumber/language-server/dist/cjs/src/wasm/startStandaloneServer");
const { NodeFiles } = require(modules + "/@cucumber/language-server/dist/cjs/src/node/NodeFiles");
const { connection } = startStandaloneServer(modules + "/@cucumber/language-service/dist", (rootUri) => new NodeFiles(rootUri));
process.on("unhandledRejection", (reason) => connection.console.error("Unhandled rejection: " + reason));
"#;
const PACKAGE_NAME: &str = "@cucumber/language-server";

/// Step keywords mapped to their tree-sitter highlight group.
const STEP_KEYWORDS: &[(&str, &str)] = &[
    ("Given ", "keyword.import"),
    ("When ", "function"),
    ("Then ", "type"),
    ("And ", "keyword"),
    ("But ", "keyword"),
    ("* ", "keyword"),
];

/// Structural keywords used in document symbols.
const SYMBOL_KEYWORDS: &[&str] = &[
    "Scenario Outline",
    "Scenario Template",
    "Scenario",
    "Feature",
    "Background",
    "Rule",
    "Examples",
    "Scenarios",
];

impl CucumberExtension {
    fn server_exists(&self) -> bool {
        fs::metadata(SERVER_PATH).map_or(false, |stat| stat.is_file())
    }

    fn server_script_path(&mut self, id: &zed::LanguageServerId) -> zed::Result<String> {
        let server_exists = self.server_exists();
        if self.did_find_server && server_exists {
            return Ok(SERVER_PATH.to_string());
        }

        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::CheckingForUpdate,
        );
        let version = zed::npm_package_latest_version(PACKAGE_NAME)?;

        if !server_exists
            || zed::npm_package_installed_version(PACKAGE_NAME)?.as_ref() != Some(&version)
        {
            zed::set_language_server_installation_status(
                id,
                &zed::LanguageServerInstallationStatus::Downloading,
            );
            let result = zed::npm_install_package(PACKAGE_NAME, &version);
            match result {
                Ok(()) => {
                    if !self.server_exists() {
                        Err(format!(
                            "installed package '{PACKAGE_NAME}' did not contain expected path '{SERVER_PATH}'",
                        ))?;
                    }
                }
                Err(error) => {
                    if !self.server_exists() {
                        Err(error)?;
                    }
                }
            }
        }

        self.did_find_server = true;
        Ok(SERVER_PATH.to_string())
    }

    /// Downloads (once) and returns the prebuilt `flutter-bdd-lsp` binary for
    /// this platform, published as a gzip asset on the release repo.
    fn flutter_bdd_binary_path(
        &mut self,
        id: &zed::LanguageServerId,
    ) -> zed::Result<String> {
        let (os, arch) = zed::current_platform();
        let triple = match (os, arch) {
            (zed::Os::Mac, zed::Architecture::Aarch64) => "aarch64-apple-darwin",
            (zed::Os::Mac, zed::Architecture::X8664) => "x86_64-apple-darwin",
            (zed::Os::Linux, zed::Architecture::X8664) => "x86_64-unknown-linux-gnu",
            (zed::Os::Linux, zed::Architecture::Aarch64) => "aarch64-unknown-linux-gnu",
            (zed::Os::Windows, zed::Architecture::X8664) => "x86_64-pc-windows-msvc",
            _ => {
                return Err(format!(
                    "flutter-bdd-lsp does not support this platform ({os:?}, {arch:?})"
                ))
            }
        };

        // Windows only launches executables that carry the `.exe` suffix.
        let binary_name = if os == zed::Os::Windows {
            format!("flutter-bdd-lsp-{triple}.exe")
        } else {
            format!("flutter-bdd-lsp-{triple}")
        };
        let binary_exists = fs::metadata(&binary_name).is_ok_and(|stat| stat.is_file());
        if self.did_find_flutter_bdd_server && binary_exists {
            return Ok(binary_name);
        }

        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::CheckingForUpdate,
        );
        let release = match zed::latest_github_release(
            FLUTTER_BDD_RELEASE_REPO,
            zed::GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        ) {
            Ok(release) => release,
            Err(error) => {
                if binary_exists {
                    // GitHub unreachable, but a previously downloaded binary works.
                    self.did_find_flutter_bdd_server = true;
                    return Ok(binary_name);
                }
                return Err(error);
            }
        };

        let asset_name = format!("{binary_name}.gz");
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == asset_name)
            .ok_or_else(|| {
                format!(
                    "release {} of {FLUTTER_BDD_RELEASE_REPO} has no asset '{asset_name}'",
                    release.version
                )
            })?;

        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::Downloading,
        );
        zed::download_file(
            &asset.download_url,
            &binary_name,
            zed::DownloadedFileType::Gzip,
        )?;
        if os != zed::Os::Windows {
            zed::make_file_executable(&binary_name)?;
        }

        self.did_find_flutter_bdd_server = true;
        Ok(binary_name)
    }
}

impl zed::Extension for CucumberExtension {
    fn new() -> Self
    where
        Self: Sized,
    {
        Self {
            did_find_server: false,
            did_find_flutter_bdd_server: false,
        }
    }

    fn language_server_command(
        &mut self,
        language_server_id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<zed::Command> {
        if language_server_id.as_ref() == FLUTTER_BDD_SERVER_ID {
            // 1. Binary explicitly configured in settings
            //    (`lsp.flutter-bdd.binary.path`).
            if let Some(binary) = LspSettings::for_worktree(FLUTTER_BDD_SERVER_ID, worktree)
                .ok()
                .and_then(|settings| settings.binary)
            {
                if let Some(path) = binary.path {
                    return Ok(zed::Command {
                        command: path,
                        args: binary.arguments.unwrap_or_default(),
                        env: Default::default(),
                    });
                }
            }
            // 2. Prebuilt binary downloaded from the release repo.
            return Ok(zed::Command {
                command: self.flutter_bdd_binary_path(language_server_id)?,
                args: Vec::new(),
                env: Default::default(),
            });
        }

        let lsp_args = vec!["--stdio".into()];
        let (command, args) = match worktree.which(SERVER_BINARY) {
            Some(command) => (command, lsp_args),
            None => {
                self.server_script_path(language_server_id)?;
                let node_modules = env::current_dir()
                    .unwrap()
                    .join("node_modules")
                    .to_string_lossy()
                    .to_string();
                let mut args = vec!["-e".into(), SERVER_LAUNCHER.into(), node_modules];
                args.extend(lsp_args);
                (zed::node_binary_path()?, args)
            }
        };
        Ok(zed::Command {
            command,
            args,
            env: Default::default(),
        })
    }

    fn language_server_initialization_options(
        &mut self,
        _language_server_id: &zed::LanguageServerId,
        worktree: &Worktree,
    ) -> zed::Result<Option<zed::serde_json::Value>> {
        Ok(LspSettings::for_worktree("cucumber", worktree)
            .ok()
            .and_then(|s| s.initialization_options.clone()))
    }

    fn language_server_workspace_configuration(
        &mut self,
        language_server_id: &zed::LanguageServerId,
        worktree: &Worktree,
    ) -> zed::Result<Option<zed::serde_json::Value>> {
        if language_server_id.as_ref() == FLUTTER_BDD_SERVER_ID {
            // The server requests the `bddWidgetTestHelper` configuration
            // section, so the value is that section's content.
            let settings = LspSettings::for_worktree(FLUTTER_BDD_SERVER_ID, worktree)
                .ok()
                .and_then(|lsp_settings| lsp_settings.settings.clone())
                .unwrap_or_else(|| zed::serde_json::json!({}));
            return Ok(Some(settings));
        }

        let settings = LspSettings::for_worktree("cucumber", worktree)
            .ok()
            .and_then(|lsp_settings| lsp_settings.settings.clone())
            .unwrap_or_default();

        let mut config = match settings {
            zed::serde_json::Value::Object(map) => map,
            _ => zed::serde_json::Map::new(),
        };

        if !config.contains_key("features") {
            config.insert(
                "features".to_string(),
                zed::serde_json::json!([
                    "features/**/*.feature",
                    "src/test/**/*.feature",
                    "tests/**/*.feature",
                    "**/*.feature"
                ]),
            );
        }

        if !config.contains_key("glue") {
            config.insert(
                "glue".to_string(),
                zed::serde_json::json!([
                    "features/**/*.{ts,js,rb,py,cs,rs,java,kt}",
                    "src/test/**/*.{java,kt}",
                    "step_definitions/**/*.{ts,js,rb,py,cs,rs}",
                    "**/*.steps.{ts,js,rb,py,cs,rs}"
                ]),
            );
        }

        Ok(Some(zed::serde_json::json!({
            "cucumber": config
        })))
    }

    fn label_for_completion(
        &self,
        _language_server_id: &zed::LanguageServerId,
        completion: Completion,
    ) -> Option<CodeLabel> {
        let label = &completion.label;

        for &(keyword, highlight) in STEP_KEYWORDS {
            if let Some(rest) = label.strip_prefix(keyword) {
                return Some(CodeLabel {
                    code: label.clone(),
                    spans: vec![
                        CodeLabelSpan::literal(keyword.trim_end(), Some(highlight.to_string())),
                        CodeLabelSpan::literal(" ", None),
                        CodeLabelSpan::literal(rest, None),
                    ],
                    filter_range: (0..label.len()).into(),
                });
            }
        }

        None
    }

    fn label_for_symbol(
        &self,
        _language_server_id: &zed::LanguageServerId,
        symbol: Symbol,
    ) -> Option<CodeLabel> {
        let name = &symbol.name;

        if name.is_empty() || !SYMBOL_KEYWORDS.iter().any(|kw| name.starts_with(kw)) {
            return None;
        }

        for keyword in SYMBOL_KEYWORDS {
            if let Some(rest) = name.strip_prefix(keyword) {
                if let Some(title) = rest.strip_prefix(": ") {
                    return Some(CodeLabel {
                        code: name.clone(),
                        spans: vec![
                            CodeLabelSpan::literal(*keyword, Some("keyword".to_string())),
                            CodeLabelSpan::literal(": ", None),
                            CodeLabelSpan::literal(title, None),
                        ],
                        filter_range: (0..name.len()).into(),
                    });
                }

                if rest.is_empty() {
                    return Some(CodeLabel {
                        code: name.clone(),
                        spans: vec![CodeLabelSpan::literal(
                            *keyword,
                            Some("keyword".to_string()),
                        )],
                        filter_range: (0..name.len()).into(),
                    });
                }
            }
        }

        None
    }
}

zed::register_extension!(CucumberExtension);
