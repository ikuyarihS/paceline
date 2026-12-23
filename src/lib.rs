//! Paceline: adaptive process governor for Windows.
//! Plan: docs/DEVELOPMENT.md. Language: Rust.
pub mod actuate;
pub mod bus;
pub mod collectors;
pub mod config;
pub mod engine;
pub mod governor;
pub mod helper_install;
pub mod import;
pub mod jobs;
pub mod learner;
pub mod mcp;
pub mod memory;
pub mod pack;
pub mod plugins;
pub mod rules;
pub mod safety;
pub mod selfmeter;
pub mod shadow;
pub mod startup;
pub mod storage;
pub mod updater;
pub mod util;
pub mod web;
