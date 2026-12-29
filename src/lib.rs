//! Paceline: adaptive process governor for Windows.
//! Plan: docs/DEVELOPMENT.md. Language: Rust.
pub mod actuate;
pub mod bus;
pub mod collectors;
pub mod config;
pub mod engine;
#[cfg(windows)]
pub mod explorer;
pub mod feel;
pub mod governor;
pub mod helper_install;
pub mod holdlog;
pub mod import;
pub mod jobs;
pub mod kin;
pub mod leaks;
pub mod learner;
pub mod mcp;
pub mod offload;
pub mod memory;
pub mod pack;
pub mod plugins;
pub mod pressure;
pub mod rules;
pub mod safety;
pub mod selfmeter;
pub mod shadow;
pub mod startlimit;
pub mod startup;
pub mod storage;
#[cfg(windows)]
pub mod stuck;
pub mod unload;
pub mod updater;
pub mod util;
pub mod web;
