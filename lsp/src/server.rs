//! Port of flutter-bdd's Zed language server (`zed/server/src/lsp.ts`):
//! JSON-RPC over stdio via `lsp-server`, all payloads as raw JSON values.
//!
//! Supported:
//!   - textDocument/publishDiagnostics  (unresolved-step warnings)
//!   - textDocument/definition          (step -> step .dart file/line)
//!   - textDocument/codeAction          ("Create step file" quick-fix with edit)
//!
//! Configuration comes from `workspace/configuration` section
//! "bddWidgetTestHelper" (Zed shim: `lsp.flutter-bdd.settings`):
//!   { stepFolderName, relativeToTestFolder, externalSteps, showUnresolvedStepWarnings }

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use serde_json::{json, Value};

use crate::bdd_options::{default_options, BddOptions};
use crate::feature_parser::parse_steps;
use crate::naming::scaffold_step_dart;
use crate::step_index::StepIndex;
use crate::step_resolver::{resolve_step, step_definition_location, unresolved_steps, StepResolution};

const SERVER_NAME: &str = "flutter-bdd";
const SECTION: &str = "bddWidgetTestHelper";
const CONFIG_REQUEST_ID: i32 = 1;

#[derive(Clone, Debug, Default)]
struct Settings {
    step_folder_name: Option<String>,
    relative_to_test_folder: Option<bool>,
    external_steps: Option<Vec<String>>,
    show_unresolved_step_warnings: Option<bool>,
}

impl Settings {
    fn to_options(&self) -> BddOptions {
        let defaults = default_options();
        BddOptions {
            step_folder_name: self
                .step_folder_name
                .clone()
                .unwrap_or(defaults.step_folder_name),
            relative_to_test_folder: self
                .relative_to_test_folder
                .unwrap_or(defaults.relative_to_test_folder),
            external_steps: self.external_steps.clone().unwrap_or_default(),
        }
    }
}

/// Copies the recognized settings keys out of an untrusted JSON value.
fn merge_settings(base: &Settings, raw: &Value) -> Settings {
    let mut next = base.clone();
    if let Some(value) = raw.get("stepFolderName").and_then(Value::as_str) {
        next.step_folder_name = Some(value.to_string());
    }
    if let Some(value) = raw.get("relativeToTestFolder").and_then(Value::as_bool) {
        next.relative_to_test_folder = Some(value);
    }
    if let Some(value) = raw.get("externalSteps").and_then(Value::as_array) {
        next.external_steps = Some(
            value
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
    }
    if let Some(value) = raw
        .get("showUnresolvedStepWarnings")
        .and_then(Value::as_bool)
    {
        next.show_unresolved_step_warnings = Some(value);
    }
    next
}

struct Server {
    root_path: PathBuf,
    settings: Settings,
    documents: HashMap<String, String>,
    index: StepIndex,
    /// Set when the server asks the client for its `workspace/configuration`.
    awaiting_config: bool,
}

pub fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (connection, io_threads) = Connection::stdio();
    let (initialize_id, params) = connection.initialize_start()?;

    let mut server = Server::new(&params);
    connection.initialize_finish(
        initialize_id,
        json!({
            "capabilities": {
                "textDocumentSync": 1, // full
                "definitionProvider": true,
                "codeActionProvider": { "codeActionKinds": ["quickfix"] },
            },
            "serverInfo": { "name": SERVER_NAME },
        }),
    )?;

    server.request_configuration(&connection);
    server.run(&connection)?;
    // The writer thread exits when the sender is dropped; join would hang
    // while the Connection is still alive.
    drop(connection);
    io_threads.join()?;
    Ok(())
}

impl Server {
    fn new(initialize_params: &Value) -> Self {
        let root_path = initialize_params
            .get("rootUri")
            .and_then(Value::as_str)
            .map(uri_to_path)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let settings = merge_settings(
            &Settings::default(),
            initialize_params
                .get("initializationOptions")
                .unwrap_or(&Value::Null),
        );
        let mut server = Self {
            root_path,
            settings,
            documents: HashMap::new(),
            index: StepIndex::with_defaults(None),
            awaiting_config: false,
        };
        server.make_index();
        server
    }

    fn make_index(&mut self) {
        let defaults = self.settings.to_options();
        self.index = StepIndex::new(
            Some(self.root_path.clone()),
            Box::new(move || defaults.clone()),
        );
    }

    fn request_configuration(&mut self, connection: &Connection) {
        self.awaiting_config = true;
        let params = json!({
            "items": [{ "scopeUri": path_to_uri(&self.root_path), "section": SECTION }],
        });
        let _ = connection.sender.send(Message::Request(Request::new(
            RequestId::from(CONFIG_REQUEST_ID),
            "workspace/configuration".to_string(),
            params,
        )));
    }

    fn run(&mut self, connection: &Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        loop {
            let msg = match connection.receiver.recv() {
                Ok(msg) => msg,
                Err(_) => break,
            };
            match msg {
                Message::Request(request) => {
                    if connection.handle_shutdown(&request)? {
                        break;
                    }
                    self.handle_request(connection, request);
                }
                Message::Notification(notification) => {
                    self.handle_notification(connection, notification);
                }
                Message::Response(response) => {
                    if self.awaiting_config && response.id == RequestId::from(CONFIG_REQUEST_ID) {
                        self.awaiting_config = false;
                        let result = response.result.unwrap_or(Value::Null);
                        let applied = match &result {
                            Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
                            other => other.clone(),
                        };
                        self.settings = merge_settings(&self.settings, &applied);
                        self.make_index();
                        self.publish_all(connection);
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_request(&mut self, connection: &Connection, request: Request) {
        let params = request.params;
        match request.method.as_str() {
            "textDocument/definition" => {
                let result = self.definition(&params);
                reply(connection, request.id, result);
            }
            "textDocument/codeAction" => {
                let result = self.code_action(connection, &params);
                reply(connection, request.id, result);
            }
            other => {
                let _ = connection.sender.send(Message::Response(Response::new_err(
                    request.id,
                    -32601,
                    format!("Method not found: {other}"),
                )));
            }
        }
    }

    fn handle_notification(&mut self, connection: &Connection, notification: Notification) {
        let params = notification.params;
        match notification.method.as_str() {
            "textDocument/didOpen" => {
                let uri = doc_uri(&params).to_string();
                let text = params
                    .pointer("/textDocument/text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.documents.insert(uri.clone(), text);
                // ponytail: no file watcher — rebuild on open/save; add
                // didChangeWatchedFiles if stale diagnoses show up.
                self.index.rebuild();
                self.publish_diagnostics(connection, &uri);
            }
            "textDocument/didChange" => {
                let uri = doc_uri(&params).to_string();
                let changes = params
                    .get("contentChanges")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if let Some(last) = changes.last() {
                    if last.get("range").is_none() {
                        if let Some(text) = last.get("text").and_then(Value::as_str) {
                            self.documents.insert(uri.clone(), text.to_string());
                        }
                    }
                }
                self.publish_diagnostics(connection, &uri);
            }
            "textDocument/didSave" => {
                let uri = doc_uri(&params).to_string();
                if let Some(text) = params.get("text").and_then(Value::as_str) {
                    self.documents.insert(uri.clone(), text.to_string());
                }
                self.index.rebuild();
                self.publish_diagnostics(connection, &uri);
            }
            "textDocument/didClose" => {
                let uri = doc_uri(&params).to_string();
                self.documents.remove(&uri);
                let _ = connection
                    .sender
                    .send(Message::Notification(Notification::new(
                        "textDocument/publishDiagnostics".to_string(),
                        json!({ "uri": uri, "diagnostics": [] }),
                    )));
            }
            "workspace/didChangeConfiguration" => {
                let raw = params.get("settings").cloned().unwrap_or(Value::Null);
                let section = raw.get(SECTION).cloned().unwrap_or(raw);
                self.settings = merge_settings(&self.settings, &section);
                self.make_index();
                self.publish_all(connection);
            }
            _ => {}
        }
    }

    fn definition(&mut self, params: &Value) -> Value {
        let uri = doc_uri(params);
        let line = params
            .pointer("/position/line")
            .and_then(Value::as_u64)
            .map(|line| line as usize);
        let text = self.documents.get(uri).cloned().unwrap_or_default();
        let steps = parse_steps(&text);
        let Some(step) = steps.iter().find(|step| Some(step.line) == line) else {
            return Value::Null;
        };
        let feature_path = uri_to_path(uri);
        let resolution = resolve_step(&step.text, &feature_path, &mut self.index);
        let Some(location) = step_definition_location(&resolution) else {
            return Value::Null;
        };
        json!({
            "uri": path_to_uri(&location.file_path),
            "range": {
                "start": { "line": location.line - 1, "character": 0 },
                "end": { "line": location.line - 1, "character": 0 },
            },
        })
    }

    fn code_action(&mut self, connection: &Connection, params: &Value) -> Value {
        let uri = doc_uri(params).to_string();
        let start_line = params
            .pointer("/range/start/line")
            .and_then(Value::as_u64);
        let end_line = params.pointer("/range/end/line").and_then(Value::as_u64);
        let diagnostics = self.diagnostics_of(&uri);
        let text = self.documents.get(&uri).cloned().unwrap_or_default();
        let mut actions: Vec<Value> = Vec::new();
        for step in parse_steps(&text) {
            if !matches!((start_line, end_line), (Some(start), Some(end)) if step.line as u64 >= start && step.line as u64 <= end)
            {
                continue;
            }
            let feature_path = uri_to_path(&uri);
            let resolution = resolve_step(&step.text, &feature_path, &mut self.index);
            let StepResolution::Missing {
                folder, file_stem, ..
            } = resolution
            else {
                continue;
            };
            let target_path = folder.join(format!("{file_stem}.dart"));
            if target_path.exists() {
                // stale index: file already on disk, so record it and re-publish
                self.index.add(&target_path);
                self.publish_diagnostics(connection, &uri);
                continue;
            }
            let new_uri = path_to_uri(&target_path);
            let step_diagnostics: Vec<Value> = diagnostics
                .iter()
                .filter(|d| {
                    d.pointer("/range/start/line").and_then(Value::as_u64)
                        == Some(step.line as u64)
                })
                .cloned()
                .collect();
            actions.push(json!({
                "title": "Create step file",
                "kind": "quickfix",
                "diagnostics": step_diagnostics,
                "edit": {
                    "documentChanges": [
                        {
                            "kind": "create",
                            "uri": new_uri,
                            "options": { "ignoreIfExists": true },
                        },
                        {
                            "textDocument": { "uri": new_uri, "version": null },
                            "edits": [
                                {
                                    "range": {
                                        "start": { "line": 0, "character": 0 },
                                        "end": { "line": 0, "character": 0 },
                                    },
                                    "newText": scaffold_step_dart(&step.text, step.has_data_table),
                                }
                            ],
                        },
                    ],
                },
            }));
        }
        Value::Array(actions)
    }

    fn diagnostics_of(&mut self, uri: &str) -> Vec<Value> {
        if !uri.ends_with(".feature") {
            return Vec::new();
        }
        if self.settings.show_unresolved_step_warnings == Some(false) {
            return Vec::new();
        }
        let Some(text) = self.documents.get(uri).cloned() else {
            return Vec::new();
        };
        let feature_path = uri_to_path(uri);
        unresolved_steps(&text, &feature_path, &mut self.index)
            .into_iter()
            .map(|diagnostic| {
                json!({
                    "severity": 2, // warning
                    "range": {
                        "start": { "line": diagnostic.line, "character": diagnostic.start_col },
                        "end": { "line": diagnostic.line, "character": diagnostic.end_col },
                    },
                    "message": diagnostic.message,
                    "source": SERVER_NAME,
                })
            })
            .collect()
    }

    fn publish_diagnostics(&mut self, connection: &Connection, uri: &str) {
        if !uri.ends_with(".feature") {
            return;
        }
        let diagnostics = self.diagnostics_of(uri);
        let _ = connection
            .sender
            .send(Message::Notification(Notification::new(
                "textDocument/publishDiagnostics".to_string(),
                json!({ "uri": uri, "diagnostics": diagnostics }),
            )));
    }

    fn publish_all(&mut self, connection: &Connection) {
        let uris: Vec<String> = self.documents.keys().cloned().collect();
        for uri in uris {
            self.publish_diagnostics(connection, &uri);
        }
    }
}

fn reply(connection: &Connection, id: RequestId, result: Value) {
    let _ = connection
        .sender
        .send(Message::Response(Response::new_ok(id, result)));
}

fn doc_uri(params: &Value) -> &str {
    params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn uri_to_path(uri: &str) -> PathBuf {
    url::Url::parse(uri)
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .unwrap_or_else(|| PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri)))
}

fn path_to_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| path.to_string_lossy().to_string())
}
