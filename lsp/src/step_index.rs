//! Indexed map of existing step files, cached per workspace root.
//!
//! Key: step file base name (e.g. `i_see_text.dart`) — exactly what
//! `get_step_filename` produces; value: absolute paths (a name may exist in
//! several folders; nearest-to-feature wins at lookup time).
//!
//! Port of the LSP subset of flutter-bdd `src/stepIndex.ts` (the VS Code
//! file-watcher/listener machinery is intentionally absent: this server
//! rebuilds on open/save).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::bdd_options::{
    default_options, find_options, resolve_package_uri, resolve_path, step_folder_base_dir,
    BddOptions,
};
use crate::js;
use crate::naming::camelize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepIndexEntry {
    /// Absolute file path of the step .dart file.
    pub file_path: PathBuf,
    /// 1-based line of the step function definition, if found.
    pub function_line: Option<usize>,
}

pub struct StepIndex {
    index: HashMap<String, Vec<StepIndexEntry>>,
    /// Insertion-ordered so duplicate-name lookups stay deterministic.
    indexed_roots: Vec<PathBuf>,
    workspace_root: Option<PathBuf>,
    get_defaults: Box<dyn Fn() -> BddOptions>,
}

impl StepIndex {
    pub fn new(
        workspace_root: Option<PathBuf>,
        get_defaults: Box<dyn Fn() -> BddOptions>,
    ) -> Self {
        Self {
            index: HashMap::new(),
            indexed_roots: Vec::new(),
            workspace_root,
            get_defaults,
        }
    }

    pub fn with_defaults(workspace_root: Option<PathBuf>) -> Self {
        Self::new(workspace_root, Box::new(default_options))
    }

    /// Looks up a step by its filename stem (e.g. `i_see_text`).
    pub fn lookup(&self, file_stem: &str, feature_path: &Path) -> Option<StepIndexEntry> {
        let entries: Vec<&StepIndexEntry> = self
            .index
            .get(&format!("{file_stem}.dart"))
            .map(|entries| entries.iter().filter(|e| e.file_path.exists()).collect())
            .unwrap_or_default();
        if entries.is_empty() {
            return None;
        }
        // Nearest to the feature file wins. TS counts the components of the
        // relative path and its `split(sep).filter(p => p !== ".")` yields 1
        // for the same directory, hence the floor of 1.
        let feature_dir = feature_path.parent().unwrap_or(feature_path);
        let mut best = entries[0];
        let mut best_dist = usize::MAX;
        for entry in entries {
            let dist = component_distance(feature_dir, entry.file_path.parent().unwrap_or(&entry.file_path));
            if dist < best_dist {
                best_dist = dist;
                best = entry;
            }
        }
        Some(best.clone())
    }

    /// Resolves the effective bdd options for a feature file (fresh per call).
    pub fn options_for(&self, feature_path: &Path) -> BddOptions {
        find_options(
            feature_path,
            self.workspace_root.as_deref(),
            &*self.get_defaults,
        )
    }

    /// Indexes the step folder(s) for a feature file, if not done yet.
    pub fn ensure_indexed(&mut self, feature_path: &Path, options: Option<&BddOptions>) {
        let opts = match options {
            Some(options) => options.clone(),
            None => self.options_for(feature_path),
        };
        let base_dir = step_folder_base_dir(feature_path, &opts, self.workspace_root.as_deref());
        let step_folder = resolve_path(&base_dir.join(&opts.step_folder_name));
        if self.indexed_roots.contains(&step_folder) {
            return;
        }
        self.index_folder(&step_folder);
        self.indexed_roots.push(step_folder);
    }

    /// Adds a single file to the index (used after scaffolding a new step).
    pub fn add(&mut self, file_path: &Path) {
        self.add_file(file_path);
    }

    /// Full rebuild of everything indexed so far.
    pub fn rebuild(&mut self) {
        let roots = self.indexed_roots.clone();
        self.index.clear();
        self.indexed_roots.clear();
        for root in roots {
            self.indexed_roots.push(root.clone());
            self.index_folder(&root);
        }
    }

    /// Resolves where a NEW step file for a feature would be created.
    pub fn target_path_for_new_step(
        &self,
        feature_path: &Path,
        options: Option<&BddOptions>,
    ) -> (PathBuf, BddOptions) {
        let opts = match options {
            Some(options) => options.clone(),
            None => self.options_for(feature_path),
        };
        let base_dir = step_folder_base_dir(feature_path, &opts, self.workspace_root.as_deref());
        (resolve_path(&base_dir.join(&opts.step_folder_name)), opts)
    }

    /// An external step (package: uri) that matches the file name, if any.
    pub fn find_external_step(
        &self,
        file_stem: &str,
        feature_path: &Path,
        options: Option<&BddOptions>,
    ) -> Option<StepIndexEntry> {
        let opts = match options {
            Some(options) => options.clone(),
            None => self.options_for(feature_path),
        };
        let file = format!("{file_stem}.dart");
        let external = opts
            .external_steps
            .iter()
            .find(|entry| entry.ends_with(&file) || entry.contains(&format!("/{file}")))?;
        let resolved = resolve_package_uri(external, self.workspace_root.as_deref())?;
        if resolved.exists() {
            let function_line = find_function_line(&resolved, &camelize(file_stem));
            return Some(StepIndexEntry {
                file_path: resolved,
                function_line,
            });
        }
        None
    }

    fn index_folder(&mut self, step_folder: &Path) {
        let mut files = Vec::new();
        walk(step_folder, &mut files);
        for file in files {
            self.add_file(&file);
        }
    }

    fn add_file(&mut self, file_path: &Path) {
        if file_path.extension().and_then(|e| e.to_str()) != Some("dart") {
            return;
        }
        let Some(base) = file_path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let stem = base.strip_suffix(".dart").unwrap_or(base);
        let entries = self.index.entry(base.to_string()).or_default();
        if !entries.iter().any(|e| e.file_path == file_path) {
            entries.push(StepIndexEntry {
                file_path: file_path.to_path_buf(),
                function_line: find_function_line(file_path, &camelize(stem)),
            });
        }
    }
}

/// Distance in path components, floored at 1 to match the TS implementation.
fn component_distance(a: &Path, b: &Path) -> usize {
    let a: Vec<_> = a.components().collect();
    let b: Vec<_> = b.components().collect();
    let common = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    (a.len() + b.len() - 2 * common).max(1)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => walk(&path, out),
            Ok(file_type) if file_type.is_file() => out.push(path),
            _ => {}
        }
    }
}

fn function_line_regex(identifier: &str) -> Regex {
    static CACHE: LazyLock<std::sync::Mutex<HashMap<String, Regex>>> =
        LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
    if let Some(re) = CACHE.lock().unwrap().get(identifier) {
        return re.clone();
    }
    let ws = js::ws_class();
    let pattern = format!(
        "Future<{ws}*void{ws}*>{ws}*{}{ws}*\\(",
        regex::escape(identifier)
    );
    let re = Regex::new(&pattern).expect("identifier is escaped");
    CACHE.lock().unwrap().insert(identifier.to_string(), re.clone());
    re
}

/// Finds `Future<void> <identifier>(` in a step file; 1-based line.
pub fn find_function_line(file_path: &Path, identifier: &str) -> Option<usize> {
    let content = std::fs::read_to_string(file_path).ok()?;
    let re = function_line_regex(identifier);
    for (i, line) in js::split_lines(&content).iter().enumerate() {
        if re.is_match(line) {
            return Some(i + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flutter-bdd-index-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_the_dart_function_line() {
        let root = tempdir("line");
        let file = root.join("i_see_text.dart");
        std::fs::write(
            &file,
            "import 'package:flutter_test/flutter_test.dart';\n\nFuture<void> iSeeText(WidgetTester tester) async {}\n",
        )
        .unwrap();
        assert_eq!(find_function_line(&file, "iSeeText"), Some(3));
        assert_eq!(find_function_line(&file, "iTapText"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_prefers_the_nearest_folder() {
        let root = tempdir("nearest");
        let feature = root.join("test").join("features").join("a.feature");
        let near = root.join("test").join("features").join("step");
        let far = root.join("test").join("step");
        std::fs::create_dir_all(&near).unwrap();
        std::fs::create_dir_all(&far).unwrap();
        std::fs::create_dir_all(feature.parent().unwrap()).unwrap();
        std::fs::write(far.join("i_see_text.dart"), "").unwrap();
        std::fs::write(near.join("i_see_text.dart"), "").unwrap();

        let mut index = StepIndex::with_defaults(Some(root.clone()));
        index.ensure_indexed(&feature, Some(&default_options()));
        let found = index.lookup("i_see_text", &feature).unwrap();
        assert_eq!(found.file_path, near.join("i_see_text.dart"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn indexes_only_dart_files_and_dedupes() {
        let root = tempdir("dedupe");
        let folder = root.join("step");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("i_see_text.dart"), "").unwrap();
        std::fs::write(folder.join("notes.txt"), "").unwrap();
        let mut index = StepIndex::with_defaults(Some(root.clone()));
        index.index_folder(&folder);
        index.add(&folder.join("i_see_text.dart"));
        assert_eq!(
            index.index.get("i_see_text.dart").map(Vec::len),
            Some(1)
        );
        assert!(index.index.get("notes.txt").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn external_steps_resolve_through_package_uris() {
        let root = tempdir("external");
        let dependency = root.join("dep").join("lib").join("step");
        std::fs::create_dir_all(&dependency).unwrap();
        std::fs::write(
            dependency.join("i_swipe.dart"),
            "Future<void> iSwipe(WidgetTester tester) async {}\n",
        )
        .unwrap();
        let feature = root.join("test").join("a.feature");
        let options = BddOptions {
            external_steps: vec!["package:dep/step/i_swipe.dart".into()],
            ..default_options()
        };
        let index = StepIndex::with_defaults(Some(root.clone()));
        let entry = index
            .find_external_step("i_swipe", &feature, Some(&options))
            .unwrap();
        assert_eq!(entry.file_path, dependency.join("i_swipe.dart"));
        assert_eq!(entry.function_line, Some(1));
        let _ = std::fs::remove_dir_all(&root);
    }
}
