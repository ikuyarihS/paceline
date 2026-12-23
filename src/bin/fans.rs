//! paceline-fans: the Fans plugin (plugins/fans.json). Reads the installed fan app's files and
//! publishes temps, fan speeds, its profile and its health warnings on the hub's bus. Changes
//! nothing in the fan app. GUI subsystem: no console window.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let dir = paceline::plugins::fans::find_dir();
    paceline::plugins::run_adapter("fans", 5, || match &dir {
        Some(d) => paceline::plugins::fans::read(d),
        None => serde_json::json!({"fans.app_running": false, "fans.warnings": [{"level": "warn", "message": "The fan app's folder was not found."}]}),
    });
}