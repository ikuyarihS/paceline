//! paceline-fans: the Fans plugin (plugins/fans.json). Reads the installed fan app's files and
//! publishes temps, fan speeds, its profile and its health warnings on the hub's bus. Changes
//! nothing in the fan app. GUI subsystem: no console window.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let mut at = paceline::plugins::fans::Finder::default();
    paceline::plugins::run_adapter("fans", 5, || match at.dir(paceline::plugins::fans::find_dir) {
        Some(d) => paceline::plugins::fans::read(d),
        // a PC without the fan app is no fault: the Plugins page says it, nothing asks for attention
        None => serde_json::json!({"fans.app_running": null, "fans.warnings": []}),
    });
}