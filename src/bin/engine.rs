//! paceline-engine: the background engine. Windows GUI subsystem = no console window ever.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    // asked by `paceline install` and `paceline update adopt` before this version is put in use
    if std::env::args().nth(1).as_deref() == Some("version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let root = paceline::util::install_root();
    if std::env::args().nth(1).as_deref() == Some("run") {
        // logon task target: this exe is GUI subsystem, so no console window opens; the console
        // launcher (paceline.exe run) runs hidden as its child
        let code = match std::env::current_exe() {
            // the session starts with this starter: the launcher reads its creation time (as its parent,
            // util::launcher_session_t0), so a stop asked while the chain starts is a stop of this session
            Ok(me) => match paceline::util::hidden(&me.with_file_name("paceline.exe").to_string_lossy()).arg("run").spawn().and_then(|mut c| {
                #[cfg(windows)]
                std::thread::spawn(|| {
                    let mut r = paceline::kin::Rest::default();
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(30));
                        r.look();
                    }
                });
                c.wait()
            }) {
                Ok(s) => s.code().unwrap_or(1),
                Err(e) => {
                    let _ = std::fs::create_dir_all(root.join("data"));
                    let _ = std::fs::write(root.join("data").join("launcher-error.txt"), e.to_string());
                    2
                }
            },
            Err(_) => 2,
        };
        std::process::exit(code);
    }
    // one engine per session: a second start (two starters, or the app starting one while the
    // launcher restarts it) exits at once instead of governing twice
    if !paceline::util::single_instance(paceline::util::ENGINE_MUTEX) {
        std::process::exit(paceline::engine::EXIT_ALREADY_RUNNING);
    }
    let ended = paceline::engine::run(&root);
    paceline::updater::stop_checks(&root);
    let code = match ended {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::create_dir_all(root.join("data"));
            let _ = std::fs::write(root.join("data").join("engine-error.txt"), e);
            2
        }
    };
    std::process::exit(code);
}
