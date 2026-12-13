//! The host clock used by both desktop and remote search queries.
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};

/// Current time and UTC offset, for date filters like `dm:today` in global search.
pub fn clock() -> arke_core::index_query::Clock {
    let now = SystemTime::now();
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    arke_core::index_query::Clock {
        now: secs,
        utc_offset: utc_offset(now).unwrap_or(0),
    }
}

/// Local offset from UTC in seconds, including DST.
pub fn utc_offset(now: SystemTime) -> Option<i64> {
    let ticks = arke_core::time::filetime_from_system_time(now)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut local_ft = FILETIME::default();
    // SAFETY: pure conversion on valid locals.
    unsafe { FileTimeToSystemTime(&raw const ft, &raw mut utc) }.ok()?;
    // SAFETY: as above. Time zone data is cached by the system; no I/O.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local) }.ok()?;
    // SAFETY: pure conversion on valid locals.
    unsafe { SystemTimeToFileTime(&raw const local, &raw mut local_ft) }.ok()?;
    let local_ticks =
        (u64::from(local_ft.dwHighDateTime) << 32) | u64::from(local_ft.dwLowDateTime);
    // 100 ns to seconds. Local time loses sub-ms precision, so round to whole minutes.
    let diff = (i128::from(local_ticks) - i128::from(ticks)) / 10_000_000;
    let minutes = (diff as f64 / 60.0).round() as i64;
    Some(minutes * 60)
}
