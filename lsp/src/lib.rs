//! Native Rust port of flutter-bdd's `bdd_widget_test` language server.
//!
//! The TypeScript core (`naming`, `featureParser`, `bddOptions`, `stepIndex`,
//! `stepResolver`) is ported 1:1 together with its unit tests, so the
//! bdd_widget_test naming/resolution contract stays byte-for-byte identical.

pub mod bdd_options;
pub mod diacritics;
pub mod feature_parser;
mod js;
pub mod naming;
pub mod server;
pub mod simple_yaml;
pub mod step_index;
pub mod step_resolver;
