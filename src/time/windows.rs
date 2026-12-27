//! Time zones from Windows: its own functions for the zone of this computer, and the ICU library
//! that comes with Windows for names like `Europe/Berlin`, which those functions don't know.

use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::Mutex;

use super::{clock_ms, unknown_zone};
use crate::model::DeviceDateTime;

/// `SYSTEMTIME`
#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

type Module = *mut c_void;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0800;

#[link(name = "kernel32")]
extern "system" {
    fn TzSpecificLocalTimeToSystemTimeEx(
        zone: *const c_void,
        local: *const SystemTime,
        utc: *mut SystemTime,
    ) -> i32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> Module;
    fn GetProcAddress(module: Module, name: *const c_char) -> *mut c_void;
}

// ICU functions. An error code above 0 is a failure, below 0 a warning.
type GetCanonicalZone =
    unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i8, *mut i32) -> i32;
type Open = unsafe extern "C" fn(*const u16, i32, *const c_char, i32, *mut i32) -> *mut c_void;
type Clear = unsafe extern "C" fn(*mut c_void);
type SetDateTime = unsafe extern "C" fn(*mut c_void, i32, i32, i32, i32, i32, i32, *mut i32);
type GetMillis = unsafe extern "C" fn(*const c_void, *mut i32) -> f64;
type Close = unsafe extern "C" fn(*mut c_void);

const UCAL_GREGORIAN: i32 = 1;

struct NamedZone {
    name: Vec<u16>,
    open: Open,
    clear: Clear,
    set_date_time: SetDateTime,
    get_millis: GetMillis,
    close: Close,
}

/// The zone from `set_time_zone`, or `None` for the one of this computer.
static ZONE: Mutex<Option<NamedZone>> = Mutex::new(None);

pub fn set_time_zone(name: &str) -> Result<(), String> {
    let zone = NamedZone::load(name)?;
    // Try it once, so that converting times can't fail later.
    let t = DeviceDateTime { year: 2026, month: 1, day: 1, hour: 12, minute: 0, second: 0 };
    zone.to_utc_s(&t).ok_or_else(|| unknown_zone(name))?;
    *ZONE.lock().unwrap() = Some(zone);
    Ok(())
}

/// Seconds from 1970 UTC to `t`, read on a clock in the chosen time zone.
pub fn to_utc_s(t: &DeviceDateTime) -> i64 {
    match &*ZONE.lock().unwrap() {
        Some(zone) => zone.to_utc_s(t),
        None => local_to_utc_s(t),
    }
    // Only for dates that don't exist, which have no offset either.
    .unwrap_or_else(|| clock_ms(t) / 1000)
}

fn local_to_utc_s(t: &DeviceDateTime) -> Option<i64> {
    let local = SystemTime {
        year: t.year,
        month: t.month.into(),
        day: t.day.into(),
        hour: t.hour.into(),
        minute: t.minute.into(),
        second: t.second.into(),
        ..Default::default()
    };
    let mut utc = SystemTime::default();
    // Without a zone, it uses the current one, with the daylight saving rules of that year.
    if unsafe { TzSpecificLocalTimeToSystemTimeEx(ptr::null(), &local, &mut utc) } == 0 {
        return None;
    }
    let utc = DeviceDateTime {
        year: utc.year,
        month: utc.month as u8,
        day: utc.day as u8,
        hour: utc.hour as u8,
        minute: utc.minute as u8,
        second: utc.second as u8,
    };
    Some(clock_ms(&utc) / 1000)
}

impl NamedZone {
    fn load(name: &str) -> Result<Self, String> {
        const MISSING: &str = "--tz needs Windows 10 version 1903 or newer.";
        let dll: Vec<u16> = "icu.dll\0".encode_utf16().collect();
        let name_w: Vec<u16> = name.encode_utf16().collect();
        unsafe {
            let icu = LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if icu.is_null() {
                return Err(MISSING.into());
            }
            let find = |function: &CStr| {
                let address = GetProcAddress(icu, function.as_ptr());
                if address.is_null() {
                    Err(MISSING.to_string())
                } else {
                    Ok(address)
                }
            };
            let get_canonical_zone: GetCanonicalZone =
                std::mem::transmute(find(c"ucal_getCanonicalTimeZoneID")?);

            // ICU silently falls back to GMT for unknown names, so check first.
            let (mut canonical, mut is_system_id, mut error) = ([0u16; 128], 0i8, 0i32);
            get_canonical_zone(
                name_w.as_ptr(),
                name_w.len() as i32,
                canonical.as_mut_ptr(),
                canonical.len() as i32,
                &mut is_system_id,
                &mut error,
            );
            if name.is_empty() || error > 0 || is_system_id == 0 {
                return Err(unknown_zone(name));
            }

            Ok(Self {
                name: name_w,
                open: std::mem::transmute::<*mut c_void, Open>(find(c"ucal_open")?),
                clear: std::mem::transmute::<*mut c_void, Clear>(find(c"ucal_clear")?),
                set_date_time: std::mem::transmute::<*mut c_void, SetDateTime>(find(
                    c"ucal_setDateTime",
                )?),
                get_millis: std::mem::transmute::<*mut c_void, GetMillis>(find(c"ucal_getMillis")?),
                close: std::mem::transmute::<*mut c_void, Close>(find(c"ucal_close")?),
            })
        }
    }

    fn to_utc_s(&self, t: &DeviceDateTime) -> Option<i64> {
        let mut error = 0i32;
        unsafe {
            let calendar = (self.open)(
                self.name.as_ptr(),
                self.name.len() as i32,
                c"en_US".as_ptr(),
                UCAL_GREGORIAN,
                &mut error,
            );
            if error > 0 || calendar.is_null() {
                return None;
            }
            // A new calendar holds the current time, including its milliseconds.
            (self.clear)(calendar);
            (self.set_date_time)(
                calendar,
                t.year.into(),
                t.month as i32 - 1,
                t.day.into(),
                t.hour.into(),
                t.minute.into(),
                t.second.into(),
                &mut error,
            );
            let ms = (self.get_millis)(calendar, &mut error);
            (self.close)(calendar);
            (error <= 0).then_some((ms / 1000.0) as i64)
        }
    }
}
