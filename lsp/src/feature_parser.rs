//! Minimal Gherkin parser matching bdd_widget_test's needs: finds every step
//! line (Given/When/Then/And/But, any dialect) with its position, tracks the
//! effective keyword for And/But inheritance, and ignores steps inside
//! comments, docstrings and Examples tables.
//!
//! Port of flutter-bdd `src/featureParser.ts`. Multilingual support mirrors
//! cucumber_gherkin's builtin dialects: a `# language: xx` header selects the
//! dialect; keywords are matched with their trailing space, `*` is a step in
//! every language.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use crate::js;

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Dialect {
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub native: String,
    pub feature: Vec<String>,
    pub rule: Vec<String>,
    pub background: Vec<String>,
    pub scenario: Vec<String>,
    #[serde(rename = "scenarioOutline")]
    pub scenario_outline: Vec<String>,
    pub examples: Vec<String>,
    pub given: Vec<String>,
    pub when: Vec<String>,
    pub then: Vec<String>,
    pub and: Vec<String>,
    pub but: Vec<String>,
}

static DIALECTS: LazyLock<HashMap<String, Dialect>> =
    LazyLock::new(|| serde_json::from_str(include_str!("dialects.json")).expect("dialects.json"));

static FALLBACK_DIALECT: LazyLock<Dialect> = LazyLock::new(|| {
    DIALECTS
        .get("en")
        .cloned()
        .unwrap_or_else(|| Dialect {
            given: vec!["Given ".into()],
            when: vec!["When ".into()],
            then: vec!["Then ".into()],
            and: vec!["And ".into()],
            but: vec!["But ".into()],
            ..Dialect::default()
        })
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKeyword {
    Given,
    When,
    Then,
    And,
    But,
}

impl StepKeyword {
    pub fn as_str(self) -> &'static str {
        match self {
            StepKeyword::Given => "given",
            StepKeyword::When => "when",
            StepKeyword::Then => "then",
            StepKeyword::And => "and",
            StepKeyword::But => "but",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedStep {
    /// 0-based line index in the document.
    pub line: usize,
    /// The step text without the keyword, trimmed.
    pub text: String,
    /// Effective keyword.
    pub keyword: StepKeyword,
    /// Start column of the step text (0-based, UTF-16 code units).
    pub text_start: usize,
    /// End column (exclusive) of the step text.
    pub text_end: usize,
    /// The keyword as written, e.g. `Given` or `Diyelim ki`.
    pub keyword_text: String,
    /// True when the line has a data table attached (a `|` line follows).
    pub has_data_table: bool,
}

fn language_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        let ws = js::ws_class();
        Regex::new(&format!(
            "^{ws}*#{ws}*language{ws}*:{ws}*([a-zA-Z\\-_]+){ws}*$"
        ))
        .unwrap()
    });
    &RE
}

pub fn dialect_for(code: Option<&str>) -> Option<&'static Dialect> {
    let code = code?;
    DIALECTS.get(code)
}

pub fn parse_feature(contents: &str) -> (Vec<ParsedStep>, Option<String>) {
    let lines = js::split_lines(contents);
    let language = detect_language(&lines);
    let dialect = dialect_for(language.as_deref()).unwrap_or(&FALLBACK_DIALECT);
    let step_keywords: [(StepKeyword, &Vec<String>); 5] = [
        (StepKeyword::Given, &dialect.given),
        (StepKeyword::When, &dialect.when),
        (StepKeyword::Then, &dialect.then),
        (StepKeyword::And, &dialect.and),
        (StepKeyword::But, &dialect.but),
    ];
    let mut steps = Vec::new();
    let mut in_doc_string = false;
    let mut doc_string_fence = "";
    let mut last_effective: Option<StepKeyword> = None;
    let mut block_openers: Vec<&str> = Vec::new();
    for list in [
        &dialect.feature,
        &dialect.rule,
        &dialect.background,
        &dialect.scenario,
        &dialect.scenario_outline,
        &dialect.examples,
    ] {
        block_openers.extend(list.iter().map(String::as_str));
    }
    block_openers.push("After:");

    for (i, raw) in lines.iter().enumerate() {
        let line = js::trim_end(raw);

        if in_doc_string {
            if js::trim(line).starts_with(doc_string_fence) {
                in_doc_string = false;
            }
            continue;
        }
        let trimmed = js::trim(line);
        if trimmed.starts_with("\"\"\"") || trimmed.starts_with("```") {
            in_doc_string = true;
            doc_string_fence = &trimmed[..3];
            continue;
        }

        // A block opener resets And/But inheritance for the new block.
        if matches_block_opener(line, &block_openers) {
            last_effective = None;
        }

        if let Some(step) = match_step(line, i, &step_keywords, last_effective) {
            // And/But/* inherit the previous step's effective keyword, per Gherkin.
            last_effective = Some(step.keyword);
            steps.push(step);
        }
    }
    (steps, language)
}

fn detect_language(lines: &[&str]) -> Option<String> {
    for line in lines.iter().take(10) {
        if let Some(m) = language_regex().captures(line) {
            return Some(m[1].to_string());
        }
    }
    None
}

fn matches_block_opener(line: &str, openers: &[&str]) -> bool {
    let t = js::trim(line);
    openers.iter().any(|opener| t.starts_with(opener))
}

fn match_step(
    line: &str,
    line_index: usize,
    keywords: &[(StepKeyword, &Vec<String>)],
    previous_effective: Option<StepKeyword>,
) -> Option<ParsedStep> {
    let trimmed = js::trim_start(line);
    if trimmed.starts_with('#') || trimmed.starts_with('|') || trimmed.starts_with('@') {
        return None;
    }
    let indent = js::utf16_len(line) - js::utf16_len(trimmed);

    // Longest matching keyword wins, so `Eğer ki` beats `Eğer`.
    let mut best: Option<(StepKeyword, String)> = None;
    for (keyword, spellings) in keywords {
        for spelling in spellings.iter() {
            let with_space = if spelling.ends_with(' ') {
                spelling.clone()
            } else {
                format!("{spelling} ")
            };
            if trimmed.starts_with(&with_space)
                && best
                    .as_ref()
                    .is_none_or(|(_, current)| js::utf16_len(&with_space) > js::utf16_len(current))
            {
                best = Some((*keyword, with_space));
            }
        }
    }
    let (keyword, spelling) = best?;
    let keyword_text = js::trim_end(&spelling).to_string();
    let rest = js::slice_from_utf16(trimmed, js::utf16_len(&spelling));
    let text = js::trim(rest);
    if text.is_empty() {
        return None;
    }
    let text_start = indent
        + js::utf16_len(&spelling)
        + (js::utf16_len(rest) - js::utf16_len(js::trim_start(rest)));
    // And/But/* resolve to the effective keyword of the previous step.
    let effective = if (keyword == StepKeyword::And || keyword == StepKeyword::But)
        && previous_effective.is_some()
    {
        previous_effective.unwrap_or(keyword)
    } else {
        keyword
    };
    Some(ParsedStep {
        line: line_index,
        text: text.to_string(),
        keyword: effective,
        keyword_text,
        text_start,
        text_end: indent + js::utf16_len(trimmed),
        has_data_table: false, // filled in by with_data_tables
    })
}

/// `parse_feature` + `with_data_tables` in one call: the step list every consumer needs.
pub fn parse_steps(contents: &str) -> Vec<ParsedStep> {
    with_data_tables(parse_feature(contents).0, contents)
}

/// Second pass: mark steps whose next non-empty line is a table row.
pub fn with_data_tables(steps: Vec<ParsedStep>, contents: &str) -> Vec<ParsedStep> {
    let lines = js::split_lines(contents);
    steps
        .into_iter()
        .map(|mut s| {
            let mut j = s.line + 1;
            while j < lines.len() && js::trim(lines[j]).is_empty() {
                j += 1;
            }
            s.has_data_table = j < lines.len() && js::trim_start(lines[j]).starts_with('|');
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keywords(contents: &str) -> Vec<String> {
        parse_feature(contents)
            .0
            .iter()
            .map(|s| s.keyword.as_str().to_string())
            .collect()
    }

    #[test]
    fn finds_given_when_then_steps_with_positions() {
        let doc = [
            "Feature: f",
            "  Scenario: s",
            "    Given the app is running",
            "    When I tap text",
            "    Then I see {'x'} text",
        ]
        .join("\n");
        let (steps, language) = parse_feature(&doc);
        assert_eq!(language, None);
        assert_eq!(
            steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            vec!["the app is running", "I tap text", "I see {'x'} text"]
        );
        assert_eq!(
            steps.iter().map(|s| s.keyword.as_str()).collect::<Vec<_>>(),
            vec!["given", "when", "then"]
        );
        assert_eq!(steps[0].line, 2);
        assert_eq!(steps[0].text_start, 10);
        assert_eq!(steps[0].text_end, 28);
        assert_eq!(steps[0].keyword_text, "Given");
    }

    #[test]
    fn tracks_and_but_inheritance() {
        let doc = [
            "Feature: f",
            "  Scenario: s",
            "    Given a",
            "    And b",
            "    But c",
            "    When d",
            "    And e",
        ]
        .join("\n");
        assert_eq!(
            keywords(&doc),
            vec!["given", "given", "given", "when", "when"]
        );
    }

    #[test]
    fn resets_and_but_inheritance_at_a_new_scenario() {
        let doc = [
            "Feature: f",
            "  Scenario: s1",
            "    Given a",
            "    And b",
            "  Scenario: s2",
            "    And c",
        ]
        .join("\n");
        assert_eq!(keywords(&doc), vec!["given", "given", "and"]);
    }

    #[test]
    fn reads_steps_from_background() {
        let doc = [
            "Feature: f",
            "  Background:",
            "    Given the app is running",
            "  Scenario: s",
            "    When I tap text",
        ]
        .join("\n");
        let steps = parse_feature(&doc).0;
        assert_eq!(
            steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            vec!["the app is running", "I tap text"]
        );
    }

    #[test]
    fn ignores_comments_docstrings_and_examples_tables() {
        let doc = [
            "Feature: f",
            "  Scenario Outline: s",
            "    Given there are <start> cucumbers",
            "    \"\"\"",
            "    Given not a step",
            "    \"\"\"",
            "    Examples:",
            "      | start |",
            "      | 12    |",
            "    # Given commented out",
        ]
        .join("\n");
        let steps = parse_feature(&doc).0;
        assert_eq!(
            steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            vec!["there are <start> cucumbers"]
        );
    }

    #[test]
    fn detects_data_tables_on_steps() {
        let doc = [
            "Feature: f",
            "  Scenario: s",
            "    Given users exist",
            "      | name |",
            "      | bob  |",
        ]
        .join("\n");
        let steps = with_data_tables(parse_feature(&doc).0, &doc);
        assert!(steps[0].has_data_table);
    }

    #[test]
    fn parses_turkish_via_language_header() {
        let doc = [
            "# language: tr",
            "Özellik: f",
            "  Senaryo: s",
            "    Diyelim ki uygulama çalışıyor",
            "    Eğer ki butona basarım",
            "    O zaman ekranı görürüm",
            "    Ve bir şey olur",
            "    Fakat başka bir şey olmaz",
        ]
        .join("\n");
        let (steps, language) = parse_feature(&doc);
        assert_eq!(language.as_deref(), Some("tr"));
        assert_eq!(
            steps.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
            vec![
                "uygulama çalışıyor",
                "butona basarım",
                "ekranı görürüm",
                "bir şey olur",
                "başka bir şey olmaz"
            ]
        );
        assert_eq!(
            steps.iter().map(|s| s.keyword.as_str()).collect::<Vec<_>>(),
            vec!["given", "when", "then", "then", "then"]
        );
    }

    #[test]
    fn accepts_star_steps_and_inherits_the_previous_keyword() {
        let doc = ["Feature: f", "  Scenario: s", "    Given a", "    * b"].join("\n");
        let steps = parse_feature(&doc).0;
        assert_eq!(
            steps.iter().map(|s| s.keyword.as_str()).collect::<Vec<_>>(),
            vec!["given", "given"]
        );
        assert_eq!(steps[1].keyword_text, "*");
    }

    #[test]
    fn reports_utf16_columns() {
        let doc = ["Feature: f", "  Scenario: s", "    Given ü a"].join("\n");
        let steps = parse_feature(&doc).0;
        assert_eq!(steps[0].text_start, 10);
        assert_eq!(steps[0].text_end, 13);
    }
}
