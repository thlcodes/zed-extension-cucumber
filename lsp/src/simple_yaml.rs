//! Tiny YAML subset for bdd_options.yaml: `key: value`, `key: [a, b]` and
//! `- item` lists of plain strings. Port of flutter-bdd `src/simpleYaml.ts`;
//! no yaml dependency because the options file is flat key/value.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::js;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YamlValue {
    Str(String),
    List(Vec<String>),
}

pub fn parse_simple_yaml(text: &str) -> HashMap<String, YamlValue> {
    let mut result: HashMap<String, YamlValue> = HashMap::new();
    let mut current_list_key: Option<String> = None;
    for raw_line in js::split_lines(text) {
        let no_comment = strip_comment(raw_line);
        if js::trim(no_comment).is_empty() {
            continue;
        }
        if let Some(list_item) = list_item_regex().captures(no_comment) {
            if let Some(key) = current_list_key.as_ref() {
                let value = unquote(js::trim(&list_item[1]));
                match result.get_mut(key) {
                    Some(YamlValue::List(existing)) => existing.push(value),
                    _ => {
                        result.insert(key.clone(), YamlValue::List(vec![value]));
                    }
                }
                continue;
            }
        }
        if let Some(kv) = key_value_regex().captures(no_comment) {
            let key = kv[1].to_string();
            let value = js::trim(&kv[2]);
            if value.is_empty() {
                result.insert(key.clone(), YamlValue::List(Vec::new()));
                current_list_key = Some(key);
            } else if value.starts_with('[') && value.ends_with(']') {
                let inner = js::trim(&value[1..value.len() - 1]);
                let items = if inner.is_empty() {
                    Vec::new()
                } else {
                    inner
                        .split(',')
                        .map(|v| unquote(js::trim(v)))
                        .collect()
                };
                result.insert(key, YamlValue::List(items));
                current_list_key = None;
            } else {
                result.insert(key, YamlValue::Str(unquote(value)));
                current_list_key = None;
            }
        }
    }
    result
}

fn list_item_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        let ws = js::ws_class();
        Regex::new(&format!("^{ws}*-{ws}*(.+)$")).unwrap()
    });
    &RE
}

fn key_value_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        let ws = js::ws_class();
        Regex::new(&format!(r"^([A-Za-z_][\w]*):{ws}*(.*)$")).unwrap()
    });
    &RE
}

/// A `#` outside quotes starts a comment.
fn strip_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (i, c) in line.char_indices() {
        if c == '\'' && !in_double {
            in_single = !in_single;
        } else if c == '"' && !in_single {
            in_double = !in_double;
        } else if c == '#' && !in_single && !in_double {
            return &line[..i];
        }
    }
    line
}

fn unquote(v: &str) -> String {
    let chars: Vec<char> = v.chars().collect();
    let quoted = chars.len() >= 2
        && ((chars[0] == '\'' && chars[chars.len() - 1] == '\'')
            || (chars[0] == '"' && chars[chars.len() - 1] == '"'));
    if quoted {
        chars[1..chars.len() - 1].iter().collect()
    } else {
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_values_and_lists() {
        let yaml = [
            "# comment",
            "stepFolderName: './steps'",
            "relativeToTestFolder: false",
            "externalSteps:",
            "  - package:a/step/one.dart",
            "  - 'package:b/step/two.dart'",
        ]
        .join("\n");
        let parsed = parse_simple_yaml(&yaml);
        assert_eq!(parsed.len(), 3);
        assert_eq!(
            parsed.get("stepFolderName"),
            Some(&YamlValue::Str("./steps".into()))
        );
        assert_eq!(
            parsed.get("relativeToTestFolder"),
            Some(&YamlValue::Str("false".into()))
        );
        assert_eq!(
            parsed.get("externalSteps"),
            Some(&YamlValue::List(vec![
                "package:a/step/one.dart".into(),
                "package:b/step/two.dart".into()
            ]))
        );
    }

    #[test]
    fn parses_inline_arrays() {
        let parsed = parse_simple_yaml("externalSteps: [package:a/a.dart, package:b/b.dart]");
        assert_eq!(
            parsed.get("externalSteps"),
            Some(&YamlValue::List(vec![
                "package:a/a.dart".into(),
                "package:b/b.dart".into()
            ]))
        );
        assert_eq!(
            parse_simple_yaml("externalSteps: []").get("externalSteps"),
            Some(&YamlValue::List(vec![]))
        );
    }

    #[test]
    fn ignores_comments_outside_quotes_only() {
        let parsed = parse_simple_yaml("stepFolderName: 'a#b' # trailing\nother: x # y");
        assert_eq!(
            parsed.get("stepFolderName"),
            Some(&YamlValue::Str("a#b".into()))
        );
        assert_eq!(parsed.get("other"), Some(&YamlValue::Str("x".into())));
    }
}
