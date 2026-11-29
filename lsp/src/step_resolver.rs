//! Resolves a step line to its target: the built-in step set, an existing
//! step file (indexed), an external step, or a not-yet-created file.
//! Port of flutter-bdd `src/stepResolver.ts`.

use std::path::PathBuf;

use crate::feature_parser::parse_steps;
use crate::naming::{get_step_filename, step_identifier, PREDEFINED_STEPS};
use crate::step_index::{StepIndex, StepIndexEntry};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepResolution {
    Builtin {
        identifier: String,
    },
    Existing {
        entry: StepIndexEntry,
        identifier: String,
    },
    External {
        entry: StepIndexEntry,
        identifier: String,
    },
    Missing {
        folder: PathBuf,
        file_stem: String,
        identifier: String,
    },
    Unnamed,
}

pub fn resolve_step(
    step_text: &str,
    feature_path: &std::path::Path,
    index: &mut StepIndex,
) -> StepResolution {
    let Some(identifier) = step_identifier(step_text) else {
        return StepResolution::Unnamed;
    };
    let Some(file_stem) = get_step_filename(step_text) else {
        return StepResolution::Unnamed;
    };

    if PREDEFINED_STEPS.contains(identifier.as_str()) {
        return StepResolution::Builtin { identifier };
    }

    let options = index.options_for(feature_path);
    index.ensure_indexed(feature_path, Some(&options));
    if let Some(entry) = index.lookup(&file_stem, feature_path) {
        return StepResolution::Existing { entry, identifier };
    }

    if let Some(entry) = index.find_external_step(&file_stem, feature_path, Some(&options)) {
        return StepResolution::External { entry, identifier };
    }

    let (folder, _) = index.target_path_for_new_step(feature_path, Some(&options));
    StepResolution::Missing {
        folder,
        file_stem,
        identifier,
    }
}

/// A resolvable step position: 1-based line, absolute file path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepLocation {
    pub file_path: PathBuf,
    pub line: usize,
}

pub fn step_definition_location(resolution: &StepResolution) -> Option<StepLocation> {
    match resolution {
        StepResolution::Existing { entry, .. } | StepResolution::External { entry, .. } => {
            Some(StepLocation {
                file_path: entry.file_path.clone(),
                line: entry.function_line.unwrap_or(1),
            })
        }
        _ => None,
    }
}

/// An unresolved-step warning, line/columns 0-based (document coordinates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepDiagnostic {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub message: String,
}

/// Unresolved-step diagnostics shared by the VS Code host and the LSP server.
pub fn unresolved_steps(
    text: &str,
    feature_path: &std::path::Path,
    index: &mut StepIndex,
) -> Vec<StepDiagnostic> {
    let mut diagnostics = Vec::new();
    for step in parse_steps(text) {
        match resolve_step(&step.text, feature_path, index) {
            StepResolution::Unnamed => diagnostics.push(StepDiagnostic {
                line: step.line,
                start_col: step.text_start,
                end_col: step.text_end,
                message: format!(
                    "Step '{}' produces no valid Dart identifier: rename the step.",
                    step.text.trim()
                ),
            }),
            StepResolution::Missing { file_stem, folder, .. } => {
                diagnostics.push(StepDiagnostic {
                    line: step.line,
                    start_col: step.text_start,
                    end_col: step.text_end,
                    message: format!(
                        "Step file not found: {file_stem}.dart (expected in {}). Use \"Create step file\" to scaffold it.",
                        folder.display()
                    ),
                })
            }
            _ => {}
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bdd_options::default_options;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flutter-bdd-resolver-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn classifies_builtin_existing_missing_and_unnamed_steps() {
        let root = tempdir("classify");
        let feature = root.join("test").join("a.feature");
        let step_dir = root.join("test").join("step");
        std::fs::create_dir_all(&step_dir).unwrap();
        std::fs::write(
            step_dir.join("i_swipe_text.dart"),
            "Future<void> iSwipeText(WidgetTester tester) async {}\n",
        )
        .unwrap();

        let mut index = StepIndex::with_defaults(Some(root.clone()));
        assert!(matches!(
            resolve_step("the app is running", &feature, &mut index),
            StepResolution::Builtin { .. }
        ));
        match resolve_step("I swipe text", &feature, &mut index) {
            StepResolution::Existing { entry, identifier } => {
                assert_eq!(identifier, "iSwipeText");
                assert_eq!(entry.function_line, Some(1));
            }
            other => panic!("unexpected resolution: {other:?}"),
        }
        match resolve_step("I fill the form", &feature, &mut index) {
            StepResolution::Missing {
                folder, file_stem, ..
            } => {
                assert_eq!(folder, step_dir);
                assert_eq!(file_stem, "i_fill_the_form");
            }
            other => panic!("unexpected resolution: {other:?}"),
        }
        assert_eq!(
            resolve_step("アプリが起動している", &feature, &mut index),
            StepResolution::Unnamed
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn diagnostics_carry_the_exact_messages_and_columns() {
        let root = tempdir("diagnostics");
        let feature = root.join("test").join("basic.feature");
        std::fs::create_dir_all(root.join("test")).unwrap();
        let text = [
            "Feature: Basic feature",
            "  Scenario: Basic scenario",
            "    Given the app is running",
            "    When I tap text",
            "    Then I see {'hello'} text",
            "    And I fill the form",
        ]
        .join("\n");

        let mut index = StepIndex::with_defaults(Some(root.clone()));
        let diagnostics = unresolved_steps(&text, &feature, &mut index);
        assert_eq!(diagnostics.len(), 1);
        let d = &diagnostics[0];
        assert_eq!(d.line, 5);
        assert_eq!(d.start_col, 8);
        assert_eq!(d.end_col, 23);
        assert_eq!(
            d.message,
            format!(
                "Step file not found: i_fill_the_form.dart (expected in {}). Use \"Create step file\" to scaffold it.",
                root.join("test").join("step").display()
            )
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unnamed_steps_are_reported() {
        let root = tempdir("unnamed");
        let feature = root.join("test").join("a.feature");
        let text = ["Feature: f", "  Scenario: s", "    Given アプリが起動している"].join("\n");
        let mut index = StepIndex::new(Some(root.clone()), Box::new(default_options));
        let diagnostics = unresolved_steps(&text, &feature, &mut index);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].message,
            "Step 'アプリが起動している' produces no valid Dart identifier: rename the step."
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
