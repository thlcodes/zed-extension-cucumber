//! End-to-end test of the real `flutter-bdd-lsp` binary: spawns it and drives
//! it over stdio with hand-rolled JSON-RPC framing. Port of flutter-bdd's
//! `src/test/unit/zedServer.test.ts`, covering framing plus the shared-core
//! resolution wiring (diagnostics + go-to-definition + create-step-file
//! quick-fix) that the Zed extension depends on.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Client {
    child: Child,
    rx: Receiver<Value>,
    messages: Vec<Value>,
    next_id: i64,
}

impl Client {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_flutter-bdd-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn flutter-bdd-lsp");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut len: Option<usize> = None;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length:") {
                        len = value.trim().parse().ok();
                    }
                }
                let Some(len) = len else { continue };
                let mut buf = vec![0u8; len];
                if reader.read_exact(&mut buf).is_err() {
                    return;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&buf) else {
                    return;
                };
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            rx,
            messages: Vec::new(),
            next_id: 1,
        }
    }

    fn send(&mut self, message: Value) {
        let json = serde_json::to_string(&message).unwrap();
        let stdin = self.child.stdin.as_mut().expect("stdin");
        write!(stdin, "Content-Length: {}\r\n\r\n{}", json.len(), json).expect("write message");
        stdin.flush().expect("flush");
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let found = self.wait_for(|messages| {
            messages.iter().any(|m| {
                m.get("id") == Some(&json!(id))
                    && (m.get("result").is_some() || m.get("error").is_some())
            })
        });
        assert!(found, "no response to {method}");
        self.messages
            .iter()
            .find(|m| m.get("id") == Some(&json!(id)))
            .cloned()
            .unwrap()
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) => {}
                Err(_) => return false,
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Reads messages until `predicate` holds for the accumulated transcript.
    fn wait_for(&mut self, predicate: impl Fn(&[Value]) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if predicate(&self.messages) {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            match self.rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
                Ok(message) => self.messages.push(message),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

}

/// Latest published diagnostics for a document suffix, if any were published.
fn diagnostics_for(messages: &[Value], suffix: &str) -> Option<Vec<Value>> {
    messages.iter().rev().find_map(|message| {
        if message.get("method").and_then(Value::as_str)
            != Some("textDocument/publishDiagnostics")
        {
            return None;
        }
        let params = message.get("params")?;
        if params.get("uri")?.as_str()?.ends_with(suffix) {
            Some(params.get("diagnostics")?.as_array()?.clone())
        } else {
            None
        }
    })
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn copy_dir(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let dest = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn fixtures_copy() -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "flutter-bdd-e2e-{}-{unique}",
        std::process::id()
    ));
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures"),
        &root,
    );
    root
}

fn file_uri(path: &Path) -> String {
    url::Url::from_file_path(path).unwrap().to_string()
}

fn open(client: &mut Client, fixtures: &Path, rel: &str) {
    let path = fixtures.join(rel);
    let text = std::fs::read_to_string(&path).unwrap();
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": file_uri(&path),
                "languageId": "feature",
                "version": 1,
                "text": text,
            }
        }),
    );
}

#[test]
fn drives_diagnostics_definition_and_quick_fix() {
    let fixtures = fixtures_copy();
    let mut client = Client::start();

    let init = client.request(
        "initialize",
        json!({ "rootUri": file_uri(&fixtures), "initializationOptions": {} }),
    );
    let init = init.get("result").expect("initialize result");
    assert_eq!(init["serverInfo"]["name"], "flutter-bdd");
    assert_eq!(init["capabilities"]["definitionProvider"], true);
    assert_eq!(init["capabilities"]["textDocumentSync"], 1);
    assert!(init["capabilities"]["codeActionProvider"]["codeActionKinds"]
        .as_array()
        .unwrap()
        .contains(&json!("quickfix")));

    client.notify("initialized", json!({}));

    // The server asks for the `bddWidgetTestHelper` section; answer like Zed.
    assert!(
        client.wait_for(|messages| messages.iter().any(|m| {
            m.get("method").and_then(Value::as_str) == Some("workspace/configuration")
        })),
        "no workspace/configuration request"
    );
    let config_id = client
        .messages
        .iter()
        .find(|m| m.get("method").and_then(Value::as_str) == Some("workspace/configuration"))
        .and_then(|m| m.get("id"))
        .cloned()
        .unwrap();
    client.send(json!({ "jsonrpc": "2.0", "id": config_id, "result": [null] }));

    // Turkish fixture: every step resolves against the indexed step folder.
    open(&mut client, &fixtures, "test/turkish.feature");
    assert!(client.wait_for(|messages| diagnostics_for(messages, "turkish.feature").is_some()));
    assert_eq!(
        diagnostics_for(&client.messages, "turkish.feature"),
        Some(vec![])
    );

    // basic.feature has one unresolved step.
    open(&mut client, &fixtures, "test/basic.feature");
    assert!(client.wait_for(|messages| diagnostics_for(messages, "basic.feature")
        .is_some_and(|diagnostics| !diagnostics.is_empty())));
    let diagnostics = diagnostics_for(&client.messages, "basic.feature").unwrap();
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("Step file not found: i_fill_the_form.dart"),
        "unexpected message: {diagnostic}"
    );
    assert_eq!(diagnostic["severity"], 2);
    assert_eq!(diagnostic["source"], "flutter-bdd");
    assert_eq!(
        diagnostic["range"],
        json!({
            "start": { "line": 5, "character": 8 },
            "end": { "line": 5, "character": 23 },
        })
    );

    // Go-to-definition points at the resolved step .dart function line.
    let location = client.request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": file_uri(&fixtures.join("test/turkish.feature")) },
            "position": { "line": 3, "character": 20 },
        }),
    );
    let location = location.get("result").expect("definition result");
    assert!(
        location["uri"]
            .as_str()
            .unwrap()
            .ends_with("uygulama_calisiyor.dart"),
        "unexpected uri: {location}"
    );
    assert_eq!(
        location["range"]["start"],
        json!({ "line": 3, "character": 0 })
    );

    // The quick-fix carries the create-file workspace edit and the scaffold.
    let actions = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": file_uri(&fixtures.join("test/basic.feature")) },
            "range": {
                "start": { "line": 5, "character": 0 },
                "end": { "line": 5, "character": 0 },
            },
            "context": { "diagnostics": [] },
        }),
    );
    let actions = actions.get("result").unwrap().as_array().unwrap().clone();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["title"], "Create step file");
    assert_eq!(actions[0]["kind"], "quickfix");
    let creates = actions[0]["edit"]["documentChanges"].as_array().unwrap();
    assert_eq!(creates[0]["kind"], "create");
    assert!(
        creates[0]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/test/step/i_fill_the_form.dart"),
        "unexpected create uri: {creates:?}"
    );
    assert!(creates[1]["edits"][0]["newText"]
        .as_str()
        .unwrap()
        .contains("Future<void> iFillTheForm(WidgetTester tester)"));

    // Stale index: the file exists on disk, so no quick-fix and no diagnostic.
    let step_path = fixtures.join("test/step/i_fill_the_form.dart");
    std::fs::write(&step_path, "// existing\n").unwrap();
    let actions = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": file_uri(&fixtures.join("test/basic.feature")) },
            "range": {
                "start": { "line": 5, "character": 0 },
                "end": { "line": 5, "character": 0 },
            },
            "context": { "diagnostics": [] },
        }),
    );
    assert_eq!(actions.get("result").unwrap(), &json!([]));
    assert!(client.wait_for(|messages| diagnostics_for(messages, "basic.feature")
        .is_some_and(|diagnostics| diagnostics.is_empty())));

    // Closing the document clears its diagnostics (a new publication, not the
    // empty one from the stale-index check above).
    let before_close = client.messages.len();
    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": file_uri(&fixtures.join("test/basic.feature")) } }),
    );
    assert!(client.wait_for(|messages| messages[before_close..].iter().any(|message| {
        message.get("method").and_then(Value::as_str)
            == Some("textDocument/publishDiagnostics")
            && message
                .pointer("/params/uri")
                .and_then(Value::as_str)
                .is_some_and(|uri| uri.ends_with("basic.feature"))
            && message
                .pointer("/params/diagnostics")
                .and_then(Value::as_array)
                .is_some_and(|diagnostics| diagnostics.is_empty())
    })));

    // shutdown/exit must actually terminate: the connection is dropped before
    // joining the io threads.
    let shutdown = client.request("shutdown", Value::Null);
    assert_eq!(shutdown.get("result"), Some(&Value::Null));
    client.notify("exit", Value::Null);
    assert!(
        client.wait_for_exit(Duration::from_secs(10)),
        "server did not exit after the exit notification"
    );

    let _ = std::fs::remove_dir_all(&fixtures);
}
