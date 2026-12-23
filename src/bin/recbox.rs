//! paceline-recbox: the RecBox plugin (plugins/recbox.json). Watches RecBox's process and its disk
//! writes and publishes recording.active on the hub's bus. Changes nothing. GUI subsystem.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let mut d = paceline::plugins::recbox::Detector::default();
    paceline::plugins::run_adapter("recbox", 3, || {
        #[cfg(windows)]
        let procs = paceline::plugins::recbox::snapshot();
        #[cfg(not(windows))]
        let procs = Vec::new();
        d.step(paceline::util::now_ms(), &procs)
    });
}