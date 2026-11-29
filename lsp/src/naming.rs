//! Faithful Rust port of flutter-bdd's `src/naming.ts`, itself a port of
//! bdd_widget_test's step naming (`string_utils.dart`, `step_generator.dart`
//! and the `diacritic` package's replacement map).
//!
//! Pipeline for a raw step line, e.g. `Given I see {'text'} widgets`:
//!   1. `parse_raw_step_line`: split `{...}` parameters out of the line;
//!      only the step NAME goes into the identifier.
//!   2. `remove_diacritics`: fold accented Latin onto ASCII (ö→o, ı→i, ş→s…).
//!   3. Strip `<placeholders>`, then every char that is not `\w` / `\s` / `\d`
//!      (JS `\w` == Dart `\w` == ASCII only), collapse whitespace.
//!   4. `camelize` → the Dart function name; `underscore` of that → the file name.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

pub use crate::diacritics::remove_diacritics;
use crate::js;

const DIGIT: u8 = 1;
const LOWER: u8 = 2;
const UNDERSCORE: u8 = 4;
const UPPER: u8 = 8;
const ALPHA: u8 = LOWER | UPPER;
const ALPHA_NUM: u8 = ALPHA | DIGIT;

fn ascii_type(ch: char) -> u8 {
    let c = ch as u32;
    if c < 128 {
        match c {
            97..=122 => LOWER,
            65..=90 => UPPER,
            48..=57 => DIGIT,
            95 => UNDERSCORE,
            _ => 0,
        }
    } else {
        0
    }
}

/// "The app is running" => "the_app_is_running"; "theAppIsRunning" => "the_app_is_running".
pub fn underscore(input: &str) -> String {
    let mut sb = String::new();
    let mut separate = false;
    for s in input.chars() {
        let ty = ascii_type(s);
        if separate && ty & UPPER != 0 {
            sb.push('_');
            sb.extend(s.to_lowercase());
            separate = true;
        } else {
            sb.extend(s.to_lowercase());
            separate = ty & ALPHA_NUM != 0 || (ty & UNDERSCORE != 0 && separate);
        }
    }
    sb
}

/// "The_app_is_running" => "theAppIsRunning".
pub fn camelize(input: &str) -> String {
    let string = input.to_lowercase();
    let mut sb = String::new();
    let mut capitalize = true;
    let mut is_beginning = true;
    let mut remove = false;
    for s in string.chars() {
        let ty = ascii_type(s);
        if capitalize && ty & ALPHA != 0 {
            if is_beginning {
                sb.push(s);
            } else {
                sb.extend(s.to_uppercase());
            }
            capitalize = false;
            remove = true;
            is_beginning = false;
        } else if ty & UNDERSCORE != 0 {
            if !remove {
                sb.push(s);
                remove = true;
            }
            capitalize = true;
        } else {
            if ty & ALPHA_NUM != 0 {
                capitalize = false;
                remove = true;
            } else {
                capitalize = true;
                remove = false;
                is_beginning = true;
            }
            sb.push(s);
        }
    }
    sb
}

/// Splits a raw step line into `[name, ...parameters]`. `{...}` groups are
/// parameters; nested braces stay inside the parameter.
pub fn parse_raw_step_line(step_line: &str) -> Vec<String> {
    let mut name = String::new();
    let mut parameters = Vec::new();
    let mut parameter = String::new();
    // Signed like the JS counter: an unbalanced `}` leaves it at -1.
    let mut brackets_nesting: i32 = 0;
    for c in step_line.chars() {
        if c == '{' {
            brackets_nesting += 1;
            if brackets_nesting == 1 {
                continue;
            }
        }
        if c == '}' {
            brackets_nesting -= 1;
            if brackets_nesting == 0 {
                parameters.push(std::mem::take(&mut parameter));
                continue;
            }
        }
        if brackets_nesting == 0 {
            name.push(c);
        } else {
            parameter.push(c);
        }
    }
    let mut out = vec![name];
    out.append(&mut parameters);
    out
}

fn examples_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<(.*?)>").unwrap());
    &RE
}

fn characters_and_numbers_regex() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"[^0-9A-Za-z_{}]+", js::WS_CLASS)).unwrap());
    &RE
}

fn repeating_spaces_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{}+", js::ws_class())).unwrap());
    &RE
}

fn camelized_string(input: &str) -> String {
    let text = remove_diacritics(input);
    let text = examples_regex().replace_all(&text, "");
    let text = characters_and_numbers_regex().replace_all(&text, "");
    let text = repeating_spaces_regex().replace_all(&text, " ");
    let text = js::trim(&text);
    let text = text.replace(' ', "_");
    camelize(&text)
}

/// The Dart identifier a step is named after, or `None` when its text names
/// nothing usable: non-ASCII scripts leave nothing behind, a leading digit or
/// underscore is not a callable name (matches stepIdentifier in step_generator.dart).
pub fn step_identifier(step_text: &str) -> Option<String> {
    let candidate = camelized_string(&parse_raw_step_line(step_text)[0]);
    let usable = !candidate.is_empty()
        && !candidate
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '_');
    if usable {
        Some(candidate)
    } else {
        None
    }
}

/// The step file name without extension: "the app is running" -> "the_app_is_running".
pub fn get_step_filename(step_text: &str) -> Option<String> {
    step_identifier(step_text).map(|identifier| underscore(&identifier))
}

fn decimal_number_regex() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$").unwrap()
    });
    &RE
}

/// JS `isNaN(Number(text))` for the non-empty string forms a `{...}` parameter
/// can take (decimal/hex/binary/octal literals, `Infinity`).
fn js_number_is_nan(text: &str) -> bool {
    let t = js::trim(text);
    if t.is_empty() {
        return false; // Number("") == 0
    }
    if t == "Infinity" || t == "+Infinity" || t == "-Infinity" {
        return false;
    }
    if let Some(digits) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some(digits) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        return digits.is_empty() || !digits.chars().all(|c| c == '0' || c == '1');
    }
    if let Some(digits) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        return digits.is_empty() || !digits.chars().all(|c| ('0'..='7').contains(&c));
    }
    if !decimal_number_regex().is_match(t) {
        return true;
    }
    t.parse::<f64>().map(|v| v.is_nan()).unwrap_or(true)
}

/// The parameter type `GenericStep` would generate for a `{...}` parameter:
/// bool for true/false, num for parseable numbers, String for quoted,
/// dynamic otherwise.
pub fn generic_parameter_type(parameter: &str) -> &'static str {
    if parameter == "true" || parameter == "false" {
        return "bool";
    }
    if !parameter.is_empty() && !js_number_is_nan(parameter) {
        return "num";
    }
    if (parameter.starts_with('"') && parameter.ends_with('"'))
        || (parameter.starts_with('\'') && parameter.ends_with('\''))
    {
        return "String";
    }
    "dynamic"
}

/// The step's `<placeholder>` names, in order, deduplicated.
pub fn example_placeholders(step_line: &str) -> Vec<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(.*?)>").unwrap());
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for caps in RE.captures_iter(step_line) {
        let name = caps[1].to_string();
        if seen.insert(name.clone()) {
            names.push(name);
        }
    }
    names
}

/// Mirrors GenericStep.content: same imports, same Usage comment, same
/// parameter typing (bool/num/String/dynamic + <placeholder> dynamics).
pub fn scaffold_step_dart(raw_line: &str, has_data_table: bool) -> String {
    let parts = parse_raw_step_line(raw_line);
    // shortcut: TS asserts a non-null identifier here; the LSP only scaffolds
    // steps that resolve as missing, which already implies one exists.
    let identifier = step_identifier(raw_line).unwrap_or_else(|| "undefined".into());
    let params = &parts[1..];
    let placeholders = example_placeholders(raw_line);
    let mut param_list = String::new();
    for (i, p) in params.iter().enumerate() {
        param_list.push_str(&format!(", {} param{}", generic_parameter_type(p), i + 1));
    }
    for p in &placeholders {
        param_list.push_str(&format!(", dynamic {p}"));
    }
    if has_data_table {
        param_list.push_str(", bdd.DataTable dataTable");
    }
    let data_table_import = if has_data_table {
        "import 'package:bdd_widget_test/data_table.dart' as bdd;\n"
    } else {
        ""
    };
    format!(
        "{data_table_import}import 'package:flutter_test/flutter_test.dart';\n\
         \n\
         /// Usage: {raw_line}\n\
         Future<void> {identifier}(WidgetTester tester{param_list}) async {{\n\
         \x20 throw UnimplementedError();\n\
         }}\n"
    )
}

/// The built-in steps of bdd_widget_test (predefinedSteps in step_generator.dart).
pub static PREDEFINED_STEPS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "theAppIsRunning",
        "iDismissThePage",
        "iDontSeeIcon",
        "iDontSeeRichText",
        "iDontSeeText",
        "iDontSeeWidget",
        "iEnterIntoInputField",
        "iSeeDisabledElevatedButton",
        "iSeeEnabledElevatedButton",
        "iSeeExactlyWidgets",
        "iSeeIcon",
        "iSeeMultipleTexts",
        "iSeeMultipleWidgets",
        "iSeeRichText",
        "iSeeText",
        "iSeeWidget",
        "iTapIcon",
        "iTapText",
        "iWait",
        "theScreenMatchesGolden",
    ]
    .into_iter()
    .collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Vec<String> {
        parse_raw_step_line(line)
    }

    #[test]
    fn maps_ascii_step_text_to_method_and_file_names() {
        assert_eq!(step_identifier("the app is running").as_deref(), Some("theAppIsRunning"));
        assert_eq!(get_step_filename("the app is running").as_deref(), Some("the_app_is_running"));
    }

    #[test]
    fn folds_diacritics() {
        assert_eq!(
            get_step_filename("los diacríticos son útil").as_deref(),
            Some("los_diacriticos_son_util")
        );
        assert_eq!(remove_diacritics("Özellik"), "Ozellik");
    }

    #[test]
    fn strips_placeholders_before_naming() {
        assert_eq!(
            step_identifier("there are <start> cucumbers").as_deref(),
            Some("thereAreCucumbers")
        );
        assert_eq!(
            example_placeholders("there are <start> cucumbers and <end> left"),
            vec!["start", "end"]
        );
    }

    #[test]
    fn splits_parameters_out_of_the_step_name() {
        assert_eq!(step_identifier("I see {'0'} text").as_deref(), Some("iSeeText"));
        assert_eq!(get_step_filename("I see {'0'} text").as_deref(), Some("i_see_text"));
        assert_eq!(parse("I see {1} users"), vec!["I see  users", "1"]);
        assert_eq!(step_identifier("I see {1} users").as_deref(), Some("iSeeUsers"));
        assert_eq!(
            step_identifier("the price is {3.14} dollars").as_deref(),
            Some("thePriceIsDollars")
        );
        assert_eq!(step_identifier("flag is {true}").as_deref(), Some("flagIs"));
    }

    #[test]
    fn keeps_nested_braces_inside_a_parameter() {
        assert_eq!(parse("I run {a{b}c} now"), vec!["I run  now", "a{b}c"]);
    }

    #[test]
    fn rejects_steps_that_name_no_usable_identifier() {
        assert_eq!(step_identifier("アプリが起動している"), None);
        assert_eq!(step_identifier("2FA is on"), None);
        assert_eq!(step_identifier("_debug mode is on"), None);
        assert_eq!(step_identifier("{5}"), None);
    }

    #[test]
    fn types_parameters_like_generic_step() {
        assert_eq!(generic_parameter_type("true"), "bool");
        assert_eq!(generic_parameter_type("false"), "bool");
        assert_eq!(generic_parameter_type("42"), "num");
        assert_eq!(generic_parameter_type("3.14"), "num");
        assert_eq!(generic_parameter_type("'text'"), "String");
        assert_eq!(generic_parameter_type("\"text\""), "String");
        assert_eq!(generic_parameter_type("foo"), "dynamic");
        // JS Number() semantics beyond the pinned cases.
        assert_eq!(generic_parameter_type("0x10"), "num");
        assert_eq!(generic_parameter_type(""), "dynamic");
        assert_eq!(generic_parameter_type("1_000"), "dynamic");
        assert_eq!(generic_parameter_type("inf"), "dynamic");
    }

    #[test]
    fn handles_turkish_step_text() {
        assert_eq!(step_identifier("uygulama çalışıyor").as_deref(), Some("uygulamaCalisiyor"));
        assert_eq!(
            get_step_filename("uygulama çalışıyor").as_deref(),
            Some("uygulama_calisiyor")
        );
        assert_eq!(step_identifier("Özellik başlıyor").as_deref(), Some("ozellikBasliyor"));
    }

    #[test]
    fn camelizes_and_underscores_like_string_utils() {
        assert_eq!(camelize("The_app_is_running"), "theAppIsRunning");
        assert_eq!(underscore("theAppIsRunning"), "the_app_is_running");
        assert_eq!(underscore("theScreenMatchesGolden"), "the_screen_matches_golden");
    }

    #[test]
    fn knows_the_builtin_steps() {
        assert!(PREDEFINED_STEPS.contains("theAppIsRunning"));
        assert!(PREDEFINED_STEPS.contains("iSeeText"));
        assert!(PREDEFINED_STEPS.contains("theScreenMatchesGolden"));
        assert!(!PREDEFINED_STEPS.contains("iDoNotExist"));
        assert_eq!(PREDEFINED_STEPS.len(), 20);
    }

    #[test]
    fn scaffolds_the_step_file_template() {
        let dart = scaffold_step_dart("I fill the form", false);
        assert_eq!(
            dart,
            "import 'package:flutter_test/flutter_test.dart';\n\
             \n\
             /// Usage: I fill the form\n\
             Future<void> iFillTheForm(WidgetTester tester) async {\n\
             \x20 throw UnimplementedError();\n\
             }\n"
        );
        assert!(!dart.contains("data_table"));
    }

    #[test]
    fn scaffolds_parameters_placeholders_and_data_tables() {
        let dart = scaffold_step_dart("I see {\"x\"} of <count>", true);
        assert!(dart.starts_with(
            "import 'package:bdd_widget_test/data_table.dart' as bdd;\nimport 'package:flutter_test/flutter_test.dart';"
        ));
        assert!(dart.contains(
            "Future<void> iSeeOf(WidgetTester tester, String param1, dynamic count, bdd.DataTable dataTable) async {"
        ));
    }
}
