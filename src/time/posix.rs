//! Time zones from libc.

use std::env;
use std::os::raw::{c_char, c_int, c_long};
use std::path::Path;

use super::unknown_zone;
use crate::model::DeviceDateTime;

/// `struct tm` as laid out by both macOS and Linux (glibc and musl).
#[repr(C)]
struct Tm {
    sec: c_int,
    min: c_int,
    hour: c_int,
    mday: c_int,
    mon: c_int,
    year: c_int,
    wday: c_int,
    yday: c_int,
    isdst: c_int,
    gmtoff: c_long,
    zone: *const c_char,
}

extern "C" {
    fn mktime(tm: *mut Tm) -> i64;
}

pub fn set_time_zone(name: &str) -> Result<(), String> {
    // libc silently falls back to UTC for unknown names, so check first.
    let is_known = !name.is_empty() && Path::new("/usr/share/zoneinfo").join(name).is_file();
    if !is_known {
        return Err(unknown_zone(name));
    }
    env::set_var("TZ", name);
    Ok(())
}

/// Seconds from 1970 UTC to `t`, read on a clock in the chosen time zone.
pub fn to_utc_s(t: &DeviceDateTime) -> i64 {
    let mut tm = Tm {
        sec: t.second.into(),
        min: t.minute.into(),
        hour: t.hour.into(),
        mday: t.day.into(),
        mon: t.month as c_int - 1,
        year: t.year as c_int - 1900,
        wday: 0,
        yday: 0,
        isdst: -1,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    unsafe { mktime(&mut tm) }
}
