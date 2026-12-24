//! Sign-in check: every app start checks itself once. When Start with Windows is on and this start was not the Run value's
//! own (PacelineApp.exe --tray, explorer.exe as the parent, within 10 min of sign-in), one line in app.log says so.
//! PACELINE_SIGNIN_AT (a local time, `YYYY-MM-DD HH:MM:SS`) replaces the session's sign-in time for probes/s7.
use crate::base::*;
use paceline::collectors::live;

const WINDOW_SECS: i64 = 600;

/// None when nothing is to be said, else the one app.log line. Times are unix seconds.
fn verdict(on: bool, tray: bool, parent: Option<&str>, signin: Option<i64>, started: i64) -> Option<String> {
    let from_explorer = parent.is_some_and(|p| p.eq_ignore_ascii_case("explorer.exe"));
    let soon = signin.is_some_and(|s| started >= s - 60 && started - s <= WINDOW_SECS);
    if !on || tray && from_explorer && soon {
        return None;
    }
    let after = |t: i64| match t.max(0) {
        t if t >= 3600 => format!("{}h{:02}m", t / 3600, t / 60 % 60),
        t if t >= 60 => format!("{}m{:02}s", t / 60, t % 60),
        t => format!("{t}s"),
    };
    let why = if !tray {
        "it was opened without --tray".into()
    } else if !from_explorer {
        format!("its parent is {}, not explorer.exe", parent.map_or("unknown", |p| p.trim_end_matches(".exe")))
    } else {
        signin.map_or("the sign-in time is unknown".into(), |s| format!("it started {} after sign-in", after(started - s)))
    };
    Some(format!(
        "sign-in check: Start with Windows is on, but this start was not from the Run value within 10 min of sign-in ({why}; sign-in {}, started {}). Shell-Core/Operational event 9707 after the next sign-in should list PacelineApp.exe",
        signin.map_or("unknown".into(), |s| stamp(s as u64)),
        stamp(started as u64)
    ))
}

pub fn check(on: bool, tray: bool) {
    let me = std::process::id();
    let mine = live::created(me);
    // the parent's program; None when it is gone or its number was used again after this start
    let parent = live::processes().into_iter().find(|p| p.pid == me).and_then(|p| Some((p.ppid, live::exe_path(p.ppid)?))).filter(|(p, _)| live::created(*p) <= mine).map(|(_, path)| live::exe_name(&path));
    if let Some(l) = verdict(on, tray, parent.as_deref(), signin_time(), (paceline::util::process_start_ms() / 1000) as i64) {
        log(&l);
    }
}

fn signin_time() -> Option<i64> {
    if let Some(t) = std::env::var("PACELINE_SIGNIN_AT").ok().filter(|t| !t.is_empty()) {
        let (d, h) = t.trim().split_once([' ', 'T'])?;
        let p: Vec<i64> = h.split(':').filter_map(|x| x.split('.').next()?.parse().ok()).collect();
        let utc = paceline::util::parse_day(d)? * 86_400 + p.first()? * 3600 + p.get(1)? * 60 + p.get(2).unwrap_or(&0);
        return Some(utc - paceline::util::local_offset_secs(utc as u64));
    }
    use windows_sys::Win32::System::RemoteDesktop::*;
    unsafe {
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSSessionInfo, &mut p, &mut n) == 0 || p.is_null() {
            return None;
        }
        let t = (*(p as *const WTSINFOW)).LogonTime;
        WTSFreeMemory(p as _);
        (t > 0).then(|| t / 10_000_000 - 11_644_473_600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_start_that_is_not_the_run_values_own_is_named() {
        assert_eq!(verdict(true, true, Some("explorer.exe"), Some(1000), 1090), None);
        assert_eq!(verdict(false, false, None, None, 0), None);
        assert!(verdict(true, false, Some("explorer.exe"), Some(1000), 1090).unwrap().contains("opened without --tray"));
        assert!(verdict(true, true, Some("cmd.exe"), Some(1000), 1090).unwrap().contains("its parent is cmd, not explorer.exe"));
        assert!(verdict(true, true, Some("explorer.exe"), Some(1000), 1000 + 3700).unwrap().contains("it started 1h01m after sign-in"));
        assert!(verdict(true, true, Some("explorer.exe"), None, 10).unwrap().contains("sign-in time is unknown"));
    }
}
