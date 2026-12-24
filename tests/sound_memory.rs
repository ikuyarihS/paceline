//! In a file of its own, so in a process of its own: it counts the memory of the whole process, and tests that run beside
//! it move that by megabytes.
use paceline::collectors::live::playing_sound;
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

fn private_kb() -> i64 {
    unsafe {
        let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, std::mem::size_of_val(&m) as u32);
        m.PrivateUsage as i64 / 1024
    }
}

/// It is asked every 5 s for weeks: 3000 calls (over 4 hours) keep no memory. It was 1.7 KB a call, 5 MB here.
#[test]
fn asking_who_plays_sound_keeps_no_memory() {
    (0..200).for_each(|_| drop(playing_sound()));
    let a = private_kb();
    (0..3000).for_each(|_| drop(playing_sound()));
    let kb = private_kb() - a;
    assert!(kb < 2500, "{kb} KB more");
}
