//! Calendar and time zone helpers (std has none, and the crate has no dependencies).

use std::env;
use std::os::raw::{c_char, c_int, c_long};
use std::path::Path;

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

/// Use a named time zone (e.g. `America/New_York`) instead of this computer's.
pub fn set_time_zone(name: &str) -> Result<(), String> {
    // libc silently falls back to UTC for unknown names, so check first.
    let is_known = !name.is_empty() && Path::new("/usr/share/zoneinfo").join(name).is_file();
    if !is_known {
        return Err(format!(
            "Unknown time zone '{}'. Use a name like Europe/Berlin or America/New_York.",
            name
        ));
    }
    env::set_var("TZ", name);
    Ok(())
}

/// Seconds to subtract from a device clock reading to get UTC, honoring daylight saving time.
pub fn utc_offset_s(t: &DeviceDateTime) -> i64 {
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
    clock_ms(t) / 1000 - unsafe { mktime(&mut tm) }
}

/// Milliseconds from 1970-01-01 00:00 to `t`, both read on the same (zone-less) clock.
pub fn clock_ms(t: &DeviceDateTime) -> i64 {
    // Days from civil date (Howard Hinnant's algorithm).
    let (m, d) = (t.month as i64, t.day as i64);
    let y = t.year as i64 - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (days * 86_400 + t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64) * 1000
}

/// Format UTC milliseconds since 1970 as an XML timestamp.
pub fn format_utc(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let rest = ms.rem_euclid(86_400_000);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year,
        month,
        day,
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: u16, month: u8, day: u8, hour: u8) -> DeviceDateTime {
        DeviceDateTime { year, month, day, hour, minute: 5, second: 9 }
    }

    #[test]
    fn clock_and_format_agree() {
        assert_eq!(clock_ms(&at(1970, 1, 1, 0)), 309_000);
        assert_eq!(format_utc(clock_ms(&at(2024, 2, 29, 23)) + 100), "2024-02-29T23:05:09.100Z");
        assert_eq!(format_utc(clock_ms(&at(2024, 3, 1, 0))), "2024-03-01T00:05:09.000Z");
        assert_eq!(format_utc(clock_ms(&at(2025, 12, 31, 12))), "2025-12-31T12:05:09.000Z");
        assert_eq!(format_utc(clock_ms(&at(2026, 1, 1, 12))), "2026-01-01T12:05:09.000Z");
    }

    // One test for everything that touches TZ, because tests share the process environment.
    #[test]
    fn time_zones() {
        assert!(set_time_zone("Europe/Atlantis").is_err());
        assert!(set_time_zone("").is_err());
        set_time_zone("Europe/Berlin").unwrap();
        assert_eq!(utc_offset_s(&at(2026, 7, 1, 4)), 7200);
        assert_eq!(utc_offset_s(&at(2026, 12, 1, 4)), 3600);
        set_time_zone("America/New_York").unwrap();
        assert_eq!(utc_offset_s(&at(2024, 7, 1, 12)), -14_400);
    }
}
