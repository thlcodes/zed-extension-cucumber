//! Reads bdd_options.yaml / build.yaml the way bdd_widget_test's
//! GeneratorOptions does (defaulting merged over included), for locating
//! step folders and external steps. Port of flutter-bdd `src/bddOptions.ts`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::js;
use crate::simple_yaml::{parse_simple_yaml, YamlValue};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BddOptions {
    pub step_folder_name: String,
    pub relative_to_test_folder: bool,
    pub external_steps: Vec<String>,
}

const DEFAULT_STEP_FOLDER: &str = "./step";
const DEFAULT_RELATIVE_TO_TEST: bool = true;

pub fn default_options() -> BddOptions {
    BddOptions {
        step_folder_name: DEFAULT_STEP_FOLDER.to_string(),
        relative_to_test_folder: DEFAULT_RELATIVE_TO_TEST,
        external_steps: Vec::new(),
    }
}

fn as_string(v: Option<&YamlValue>) -> Option<&str> {
    match v {
        Some(YamlValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn as_array(v: Option<&YamlValue>) -> Vec<String> {
    match v {
        Some(YamlValue::List(list)) => list.clone(),
        Some(YamlValue::Str(s)) => vec![s.clone()],
        None => Vec::new(),
    }
}

/// Finds the options for a feature file: walks up from the feature to the
/// workspace/package root, reading bdd_options.yaml then build.yaml
/// (build.yaml: targets -> * -> builders -> bdd_widget_test -> options).
pub fn find_options(
    feature_path: &Path,
    workspace_root: Option<&Path>,
    get_defaults: &dyn Fn() -> BddOptions,
) -> BddOptions {
    let mut options = get_defaults();
    for root in candidate_roots(feature_path, workspace_root) {
        let bdd_options_path = root.join("bdd_options.yaml");
        if bdd_options_path.exists() {
            if let Ok(raw) = std::fs::read_to_string(&bdd_options_path) {
                let parsed = parse_simple_yaml(&raw);
                options = merge_options(&options, &yaml_to_options(&parsed));
                break; // nearest bdd_options.yaml wins
            }
        }
        let build_yaml_path = root.join("build.yaml");
        if build_yaml_path.exists() {
            if let Ok(raw) = std::fs::read_to_string(&build_yaml_path) {
                if let Some(options_block) = extract_build_yaml_options(&raw) {
                    let parsed = parse_simple_yaml(&options_block);
                    options = merge_options(&options, &yaml_to_options(&parsed));
                    break;
                }
            }
        }
    }
    options
}

fn yaml_to_options(raw: &HashMap<String, YamlValue>) -> BddOptions {
    BddOptions {
        step_folder_name: as_string(raw.get("stepFolderName"))
            .unwrap_or(DEFAULT_STEP_FOLDER)
            .to_string(),
        relative_to_test_folder: match raw.get("relativeToTestFolder") {
            None => DEFAULT_RELATIVE_TO_TEST,
            Some(_) => as_string(raw.get("relativeToTestFolder")) == Some("true"),
        },
        external_steps: as_array(raw.get("externalSteps")),
    }
}

/// build.yaml nests the same options under builders -> bdd_widget_test -> options.
fn extract_build_yaml_options(build_yaml: &str) -> Option<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        let ws = js::ws_class();
        Regex::new(&format!(
            r"(?s)bdd_widget_test:.*?options:{ws}*\n((?:[ \t]+[^\n]*\n?)*)"
        ))
        .unwrap()
    });
    RE.captures(build_yaml)
        .map(|caps| caps[1].to_string())
}

fn merge_options(a: &BddOptions, b: &BddOptions) -> BddOptions {
    BddOptions {
        step_folder_name: if a.step_folder_name != DEFAULT_STEP_FOLDER {
            a.step_folder_name.clone()
        } else {
            b.step_folder_name.clone()
        },
        relative_to_test_folder: a.relative_to_test_folder && b.relative_to_test_folder,
        external_steps: a
            .external_steps
            .iter()
            .chain(b.external_steps.iter())
            .cloned()
            .collect(),
    }
}

/// Lexical `path.resolve` (normalizes `.`/`..` without touching the filesystem).
pub(crate) fn resolve_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in p.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn candidate_roots(feature_path: &Path, workspace_root: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut dir = feature_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| feature_path.to_path_buf());
    let stop = workspace_root.map(resolve_path);
    for _ in 0..64 {
        roots.push(dir.clone());
        if let Some(stop) = &stop {
            if resolve_path(&dir) == *stop {
                break;
            }
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    if let Some(root) = workspace_root {
        let resolved = resolve_path(root);
        if !roots.contains(&resolved) {
            roots.push(resolved);
        }
    }
    roots
}

/// Resolves the base directory that a stepFolderName is relative to, per
/// get_path_to_step_folder.dart: `./`-prefixed folders sit next to the feature
/// file; everything else is relative to the test folder (relativeToTestFolder).
pub fn step_folder_base_dir(
    feature_path: &Path,
    options: &BddOptions,
    workspace_root: Option<&Path>,
) -> PathBuf {
    if options.step_folder_name.starts_with("./") || options.step_folder_name.starts_with("../") {
        return feature_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| feature_path.to_path_buf());
    }
    if options.relative_to_test_folder {
        let feature_dir = feature_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| feature_path.to_path_buf());
        return find_enclosing_dir(&feature_dir, "test", workspace_root).unwrap_or_else(|| {
            workspace_root
                .map(Path::to_path_buf)
                .unwrap_or(feature_dir)
                .join("test")
        });
    }
    workspace_root
        .map(Path::to_path_buf)
        .unwrap_or_else(|| feature_path.to_path_buf())
}

fn find_enclosing_dir(start: &Path, name: &str, stop_at: Option<&Path>) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    let stop = stop_at.map(resolve_path);
    for _ in 0..64 {
        let candidate = dir.join(name);
        if candidate.exists() && candidate.is_dir() {
            return Some(candidate);
        }
        if let Some(stop) = &stop {
            let resolved = resolve_path(&dir);
            if resolved == *stop {
                return None;
            }
            if resolved.to_string_lossy().chars().count() < stop.to_string_lossy().chars().count() {
                return None;
            }
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => return None,
        }
    }
    None
}

/// Resolves a `package:foo/bar.dart` external step to a file path using the
/// workspace's Dart package layout (package_config.json / lib dirs).
pub fn resolve_package_uri(uri: &str, workspace_root: Option<&Path>) -> Option<PathBuf> {
    let Some(rest) = uri.strip_prefix("package:") else {
        return Some(PathBuf::from(uri));
    };
    let slash = rest.find('/')?;
    if slash == 0 {
        return None;
    }
    let pkg = &rest[..slash];
    let rel = &rest[slash + 1..];
    let root = workspace_root?;
    // .dart_tool/package_config.json
    let config_path = root.join(".dart_tool").join("package_config.json");
    if config_path.exists() {
        if let Ok(raw) = std::fs::read_to_string(&config_path) {
            if let Ok(config) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(packages) = config.get("packages").and_then(|v| v.as_array()) {
                    if let Some(entry) = packages
                        .iter()
                        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(pkg))
                    {
                        if let Some(root_uri) = entry.get("rootUri").and_then(|v| v.as_str()) {
                            let package_root = if root_uri.starts_with("file://") {
                                url::Url::parse(root_uri)
                                    .ok()
                                    .and_then(|url| url.to_file_path().ok())
                            } else {
                                Some(resolve_path(&root.join(root_uri)))
                            };
                            if let Some(package_root) = package_root {
                                return Some(package_root.join("lib").join(rel));
                            }
                        }
                    }
                }
            }
        }
    }
    // layout guess: <root>/<pkg>/lib/<rel> or <root>/packages/<pkg>/lib/<rel>
    for guess in [
        root.join(pkg).join("lib").join(rel),
        root.join("packages").join(pkg).join("lib").join(rel),
    ] {
        if guess.exists() {
            return Some(guess);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flutter-bdd-options-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn yaml_options_default_and_override() {
        let mut raw = HashMap::new();
        let options = yaml_to_options(&raw);
        assert_eq!(options, default_options());

        raw.insert("stepFolderName".into(), YamlValue::Str("./steps".into()));
        raw.insert("relativeToTestFolder".into(), YamlValue::Str("false".into()));
        raw.insert(
            "externalSteps".into(),
            YamlValue::List(vec!["package:a/step/one.dart".into()]),
        );
        let options = yaml_to_options(&raw);
        assert_eq!(options.step_folder_name, "./steps");
        assert!(!options.relative_to_test_folder);
        assert_eq!(options.external_steps, vec!["package:a/step/one.dart"]);
    }

    #[test]
    fn finds_the_nearest_bdd_options_yaml() {
        let root = tempdir("nearest");
        let package = root.join("app");
        let feature = package.join("test").join("features").join("a.feature");
        std::fs::create_dir_all(feature.parent().unwrap()).unwrap();
        std::fs::write(
            package.join("bdd_options.yaml"),
            "stepFolderName: './steps'\n",
        )
        .unwrap();
        let options = find_options(&feature, Some(&root), &default_options);
        assert_eq!(options.step_folder_name, "./steps");

        // A nearer file wins over an ancestor's.
        std::fs::write(
            feature.parent().unwrap().join("bdd_options.yaml"),
            "externalSteps:\n  - package:a/x.dart\n",
        )
        .unwrap();
        let options = find_options(&feature, Some(&root), &default_options);
        assert_eq!(options.step_folder_name, DEFAULT_STEP_FOLDER);
        assert_eq!(options.external_steps, vec!["package:a/x.dart"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_build_yaml_options() {
        assert_eq!(
            extract_build_yaml_options(
                "targets:\n  $default:\n    builders:\n      bdd_widget_test:\n        options:\n          stepFolderName: ./step\n"
            )
            .as_deref(),
            Some("          stepFolderName: ./step\n")
        );
        assert_eq!(extract_build_yaml_options("name: app\n"), None);
    }

    #[test]
    fn step_folder_base_dir_follows_the_package_rules() {
        let root = tempdir("base");
        let package = root.join("app");
        let test_dir = package.join("test");
        let feature = test_dir.join("features").join("a.feature");
        std::fs::create_dir_all(feature.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&test_dir).unwrap();

        let dot_relative = BddOptions {
            step_folder_name: "./step".into(),
            ..default_options()
        };
        assert_eq!(
            step_folder_base_dir(&feature, &dot_relative, Some(&root)),
            feature.parent().unwrap()
        );

        let package_relative = BddOptions {
            step_folder_name: "step".into(),
            ..default_options()
        };
        assert_eq!(
            step_folder_base_dir(&feature, &package_relative, Some(&root)),
            test_dir
        );

        let workspace_relative = BddOptions {
            step_folder_name: "step".into(),
            relative_to_test_folder: false,
            ..default_options()
        };
        assert_eq!(
            step_folder_base_dir(&feature, &workspace_relative, Some(&root)),
            root
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_package_uris_from_layout_guesses() {
        let root = tempdir("packages");
        let step = root.join("a").join("lib").join("step").join("one.dart");
        std::fs::create_dir_all(step.parent().unwrap()).unwrap();
        std::fs::write(&step, "").unwrap();
        assert_eq!(
            resolve_package_uri("package:a/step/one.dart", Some(&root)),
            Some(step)
        );
        assert_eq!(resolve_package_uri("package:a/missing.dart", Some(&root)), None);
        assert_eq!(resolve_package_uri("/plain/path.dart", Some(&root)), Some("/plain/path.dart".into()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
