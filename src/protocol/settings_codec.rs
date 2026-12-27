//! Settings, sport profiles, lifetime totals and memory status of the ROX GPS 7.0.
//!
//! Layouts and option values taken from `Rox70Decoder.encodeCommonSettings`,
//! `encodeCommonSportprofile`, `ViewTemplatesROX70` and the `*DataProvider` classes in SIGMA
//! Data Center. Changes are made to the raw block read from the device, so that bytes whose
//! meaning is unknown keep their value.

use crate::model::Totals;
use crate::protocol::track_codec::decode_padded_latin1;

pub const SETTINGS_SIZE: usize = 52;
pub const PROFILE_SIZE: usize = 84;
pub const TOTALS_SIZE: usize = 24;
pub const MEMORY_SIZE: usize = 24;
pub const PROFILE_COUNT: u8 = 3;
pub const PAGE_COUNT: usize = 6;

pub fn decode_totals(b: &[u8]) -> Totals {
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    Totals {
        activity_count: u32_at(0),
        duration_s: u32_at(4) / 10,
        distance_m: u32_at(8),
        ascent_m: u32_at(12),
        descent_m: (u32_at(16) as i32).unsigned_abs(), // stored as a negative number
        calories: u32_at(20),
    }
}

/// Free memory as a percentage, and as riding time for the given recording interval.
pub fn decode_memory(b: &[u8], interval_s: u32) -> (u32, u32) {
    const TOTAL_BLOCKS: u32 = 1355;
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    // Bytes 4..8 hold the free seconds at the 1 s interval.
    (u32_at(0) * 100 / TOTAL_BLOCKS, u32_at(4).saturating_mul(interval_s))
}

/// A setting with a fixed list of values, stored in some bits of one byte.
struct Setting {
    key: &'static str,
    byte: usize,
    shift: u8,
    bits: u8,
    /// (name, stored value)
    options: &'static [(&'static str, u8)],
}

const fn setting(
    key: &'static str,
    byte: usize,
    shift: u8,
    bits: u8,
    options: &'static [(&'static str, u8)],
) -> Setting {
    Setting { key, byte, shift, bits, options }
}

/// The device stores these flags inverted.
const ON_OFF: &[(&str, u8)] = &[("on", 0), ("off", 1)];
const ALARM_DISTANCES: &[(&str, u8)] = &[("off", 0), ("40m", 1), ("80m", 2), ("120m", 3)];

const SETTINGS: &[Setting] = &[
    setting("summer-time", 43, 5, 1, ON_OFF),
    setting("clock-format", 42, 6, 1, &[("24h", 0), ("12h", 1)]),
    setting("date-format", 42, 7, 1, &[("eu", 0), ("us", 1)]),
    setting("speed-unit", 42, 1, 1, &[("kmh", 0), ("mph", 1)]),
    setting("distance-unit", 42, 2, 1, &[("km", 0), ("miles", 1)]),
    setting("altitude-unit", 42, 3, 1, &[("m", 0), ("ft", 1)]),
    setting("temperature-unit", 42, 4, 1, &[("celsius", 0), ("fahrenheit", 1)]),
    setting(
        "language",
        44,
        0,
        3,
        &[("en", 0), ("de", 1), ("fr", 2), ("es", 3), ("it", 4), ("nl", 5), ("pl", 6), ("cs", 7)],
    ),
    setting(
        "recording-interval",
        45,
        0,
        3,
        &[("1s", 0), ("2s", 1), ("5s", 2), ("10s", 3), ("20s", 4)],
    ),
    setting("off-track-alarm", 47, 0, 3, ALARM_DISTANCES),
    setting("waypoint-alarm", 47, 4, 4, ALARM_DISTANCES),
    setting("system-tone", 43, 6, 1, ON_OFF),
    setting("button-tone", 43, 7, 1, ON_OFF),
    setting("auto-off", 45, 4, 3, &[("5min", 0), ("30min", 1), ("1h", 2), ("off", 3)]),
    setting("backlight-time", 46, 0, 3, &[("30s", 0), ("2min", 1), ("5min", 2), ("always", 3)]),
];

const TIME_ZONE_BYTE: usize = 48;
/// Zones by the number the device stores. After these come plain offsets, see `OFFSETS`.
/// Spelling follows the device's menu, except for obvious typos.
const TIME_ZONES: &[(&str, &str)] = &[
    ("Almaty", "+06:00"),
    ("Athens", "+02:00"),
    ("Auckland", "+12:00"),
    ("Azores", "-01:00"),
    ("Baghdad", "+03:00"),
    ("Baku", "+04:00"),
    ("Bangkok", "+07:00"),
    ("Beijing", "+08:00"),
    ("Berlin", "+01:00"),
    ("Bern", "+01:00"),
    ("Brasilia", "-03:00"),
    ("Brussels", "+01:00"),
    ("Budapest", "+01:00"),
    ("BuenosAires", "-03:00"),
    ("Cairo", "+02:00"),
    ("Canberra", "+10:00"),
    ("CapeVerde", "-01:00"),
    ("Caracas", "-04:00"),
    ("Chennai", "+05:30"),
    ("Copenhagen", "+01:00"),
    ("Darwin", "+09:30"),
    ("Dublin", "+00:00"),
    ("Edinburgh", "+00:00"),
    ("Fiji", "+12:00"),
    ("Georgetown", "-03:00"),
    ("Greenland", "-03:00"),
    ("Guam", "+10:00"),
    ("Hanoi", "+07:00"),
    ("HongKong", "+08:00"),
    ("Islamabad", "+05:00"),
    ("Istanbul", "+02:00"),
    ("Jakarta", "+07:00"),
    ("Jerusalem", "+02:00"),
    ("Kabul", "+04:30"),
    ("Karachi", "+05:00"),
    ("Kuwait", "+03:00"),
    ("Lima", "-05:00"),
    ("Lisbon", "+00:00"),
    ("London", "+00:00"),
    ("Madrid", "+01:00"),
    ("Magadan", "+11:00"),
    ("Melbourne", "+10:00"),
    ("Mexico", "-06:00"),
    ("Mid-Atlantic", "-02:00"),
    ("Monrovia", "+00:00"),
    ("Moscow", "+03:00"),
    ("Mumbai", "+05:30"),
    ("Muscat", "+04:00"),
    ("Newfoundland", "-03:30"),
    ("Paris", "+01:00"),
    ("Prague", "+01:00"),
    ("Quito", "-05:00"),
    ("Rome", "+01:00"),
    ("Samoa", "-11:00"),
    ("Santiago", "-04:00"),
    ("Seoul", "+09:00"),
    ("Singapore", "+08:00"),
    ("SolomonIslands", "+11:00"),
    ("Sydney", "+10:00"),
    ("Taipei", "+08:00"),
    ("Tashkent", "+05:00"),
    ("Tehran", "+03:30"),
    ("Tokyo", "+09:00"),
    ("US-Alaska", "-09:00"),
    ("US-Arizona", "-07:00"),
    ("US-Atlantic", "-04:00"),
    ("US-Central", "-06:00"),
    ("US-Eastern", "-05:00"),
    ("US-Hawaii", "-10:00"),
    ("US-Mountain", "-07:00"),
    ("US-Pacific", "-08:00"),
    ("Vienna", "+01:00"),
    ("Vladivostok", "+10:00"),
    ("Wellington", "+12:00"),
    ("Yangon", "+06:30"),
    ("Yerevan", "+04:00"),
];
/// Plain offsets from -14:00 to +14:00 in half-hour steps follow the named zones.
const OFFSETS: u8 = 57;

fn time_zone_name(value: u8) -> String {
    if let Some((city, offset)) = TIME_ZONES.get(value as usize) {
        return format!("{} (UTC{})", city, offset);
    }
    let step = value - TIME_ZONES.len() as u8;
    if step >= OFFSETS {
        return format!("unknown ({})", value);
    }
    let half_hours = step as i32 - 28;
    let sign = if half_hours < 0 { '-' } else { '+' };
    format!("{}{:02}:{:02}", sign, half_hours.abs() / 2, half_hours.abs() % 2 * 30)
}

fn parse_time_zone(name: &str) -> Option<u8> {
    let all = 0..TIME_ZONES.len() as u8 + OFFSETS;
    all.into_iter().find(|&v| {
        let full = time_zone_name(v);
        full.split(' ').next().unwrap().eq_ignore_ascii_case(name)
    })
}

/// All supported settings as (key, current value).
pub fn describe_settings(b: &[u8]) -> Vec<(&'static str, String)> {
    let mut out = vec![("time-zone", time_zone_name(b[TIME_ZONE_BYTE]))];
    for s in SETTINGS {
        let value = b[s.byte] >> s.shift & mask(s);
        let name = s.options.iter().find(|o| o.1 == value);
        out.push((s.key, name.map_or(format!("unknown ({})", value), |o| o.0.to_string())));
    }
    out
}

/// Change one setting in a raw settings block.
pub fn change_setting(b: &mut [u8], key: &str, value: &str) -> Result<(), String> {
    if key == "time-zone" {
        b[TIME_ZONE_BYTE] = parse_time_zone(value).ok_or_else(|| {
            let names: Vec<_> = TIME_ZONES.iter().map(|z| z.0).collect();
            format!(
                "Unknown time zone '{}'. Use an offset without summer time such as +01:00, or one of: {}",
                value,
                names.join(", ")
            )
        })?;
        return Ok(());
    }
    let s = SETTINGS.iter().find(|s| s.key == key).ok_or_else(|| {
        let keys: Vec<_> = SETTINGS.iter().map(|s| s.key).collect();
        format!("Unknown setting '{}'. Use one of: time-zone, {}", key, keys.join(", "))
    })?;
    let option = s.options.iter().find(|o| o.0.eq_ignore_ascii_case(value)).ok_or_else(|| {
        let names: Vec<_> = s.options.iter().map(|o| o.0).collect();
        format!("Unknown value '{}' for {}. Use one of: {}", value, key, names.join(", "))
    })?;
    b[s.byte] = b[s.byte] & !(mask(s) << s.shift) | option.1 << s.shift;
    Ok(())
}

fn mask(s: &Setting) -> u8 {
    ((1u16 << s.bits) - 1) as u8
}

pub fn recording_interval_s(settings: &[u8]) -> Option<u32> {
    [1, 2, 5, 10, 20].get((settings[45] & 7) as usize).copied()
}

/// Fields of each page layout, in the device's order: `W` spans the page or is tall, `n` is a
/// small field.
const LAYOUTS: &[(u8, &str)] = &[
    (1, "W"),
    (2, "WW"),
    (3, "WW"),
    (4, "WW"),
    (7, "WWW"),
    (8, "Wnn"),
    (9, "nnW"),
    (11, "WnnW"),
    (12, "nnnW"),
    (13, "Wnnnn"),
    (14, "nnWnn"),
    (15, "nnnnW"),
    (16, "nnnnW"),
    (17, "nnnnnn"),
];

/// Values a data page can show. The last ones only fit into a `W` field.
const FUNCTIONS: &[(u8, &str)] = &[
    (1, "speed"),
    (2, "avg-speed"),
    (3, "max-speed"),
    (4, "distance"),
    (5, "exercise-time"),
    (6, "trip-time"),
    (7, "calories"),
    (8, "clock"),
    (9, "date"),
    (10, "temperature"),
    (11, "min-temperature"),
    (12, "max-temperature"),
    (13, "altitude"),
    (14, "gradient"),
    (15, "climb-rate"),
    (17, "ascent"),
    (18, "max-altitude"),
    (19, "uphill-distance"),
    (20, "uphill-time"),
    (21, "uphill-avg-speed"),
    (22, "uphill-avg-climb-rate"),
    (23, "uphill-max-climb-rate"),
    (24, "uphill-avg-gradient"),
    (25, "uphill-max-gradient"),
    (26, "descent"),
    (27, "downhill-distance"),
    (28, "downhill-time"),
    (29, "downhill-avg-speed"),
    (30, "downhill-avg-climb-rate"),
    (31, "downhill-max-climb-rate"),
    (32, "downhill-avg-gradient"),
    (33, "downhill-max-gradient"),
    (34, "gps-accuracy"),
    (35, "battery"),
    (37, "time-to-destination"),
    (38, "arrival-time"),
    (39, "distance-to-destination"),
    (40, "direction"),
    (43, "autolap-number"),
    (44, "autolap-time"),
    (45, "autolap-distance"),
    (46, "autolap-avg-speed"),
    (47, "autolap-max-speed"),
    (48, "autolap-calories"),
    (49, "autolap-avg-altitude"),
    (50, "autolap-max-altitude"),
    (51, "autolap-ascent"),
    (52, "autolap-descent"),
    (57, "lap-number"),
    (58, "lap-time"),
    (59, "lap-distance"),
    (60, "lap-avg-speed"),
    (61, "lap-max-speed"),
    (62, "lap-calories"),
    (63, "lap-avg-altitude"),
    (64, "lap-max-altitude"),
    (65, "lap-ascent"),
    (66, "lap-descent"),
    (16, "altitude-graph"),
    (42, "track"),
];
const LARGE_FUNCTIONS: [u8; 2] = [16, 42];

pub fn profile_name(profile: &[u8]) -> String {
    decode_padded_latin1(&profile[18..21])
}

/// Bytes of one data page: layout, six values, and an unused byte.
fn page_range(page: usize) -> std::ops::Range<usize> {
    let start = 22 + (page - 1) * 8;
    start..start + 8
}

/// Layout and values of a data page (1 to 6), or `None` if it is switched off.
pub fn describe_page(profile: &[u8], page: usize) -> Option<(u8, Vec<String>)> {
    let b = &profile[page_range(page)];
    if b[0] == 0 {
        return None;
    }
    let count = LAYOUTS.iter().find(|l| l.0 == b[0]).map_or(6, |l| l.1.len());
    let name = |id: &u8| match FUNCTIONS.iter().find(|f| f.0 == *id) {
        Some(f) => f.1.to_string(),
        None => format!("unknown ({})", id),
    };
    Some((b[0], b[1..1 + count].iter().map(name).collect()))
}

pub fn switch_page_off(profile: &mut [u8], page: usize) -> Result<(), String> {
    if page == 1 {
        return Err("Page 1 can't be switched off.".into());
    }
    profile[page_range(page).start] = 0;
    Ok(())
}

pub fn change_page(
    profile: &mut [u8],
    page: usize,
    layout: u8,
    values: &[&str],
) -> Result<(), String> {
    let (_, fields) = LAYOUTS
        .iter()
        .find(|l| l.0 == layout)
        .ok_or_else(|| format!("Unknown layout {}. Available layouts:\n{}", layout, page_help()))?;
    if values.len() != fields.len() {
        return Err(format!(
            "Layout {} has {} fields, but {} values were given.",
            layout,
            fields.len(),
            values.len()
        ));
    }
    let mut ids = Vec::new();
    for (i, (value, field)) in values.iter().zip(fields.chars()).enumerate() {
        let (id, _) = FUNCTIONS
            .iter()
            .find(|f| f.1.eq_ignore_ascii_case(value))
            .ok_or_else(|| format!("Unknown value '{}'.\n{}", value, page_help()))?;
        if LARGE_FUNCTIONS.contains(id) && field != 'W' {
            return Err(format!(
                "'{}' doesn't fit into field {} of layout {}.",
                value,
                i + 1,
                layout
            ));
        }
        ids.push(*id);
    }
    let start = page_range(page).start;
    profile[start] = layout;
    profile[start + 1..start + 1 + ids.len()].copy_from_slice(&ids);
    Ok(())
}

pub fn page_help() -> String {
    let mut out = String::from("Layouts and their fields (W = large, n = small):\n");
    for (id, fields) in LAYOUTS {
        out.push_str(&format!("  {:<3} {}\n", id, fields));
    }
    let names: Vec<_> = FUNCTIONS.iter().map(|f| f.1).collect();
    out.push_str(&format!(
        "Values: {}\n(altitude-graph and track need a large field)",
        names.join(", ")
    ));
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Invented settings in the layout of a ROX GPS 7.0.
    pub fn sample_settings() -> Vec<u8> {
        let mut b = vec![0u8; SETTINGS_SIZE];
        b[..11].copy_from_slice(b"ROX GPS 7.0");
        b[42..52].copy_from_slice(&[193, 2, 2, 3, 18, 34, 38, 3, 255, 255]);
        b
    }

    pub fn sample_profile() -> Vec<u8> {
        let mut b = vec![0u8; PROFILE_SIZE];
        b[17..21].copy_from_slice(b"\x01ABC");
        b[22..46].copy_from_slice(&[
            13, 1, 4, 17, 8, 5, 8, 255, 4, 1, 4, 42, 1, 4, 8, 255, 9, 14, 17, 16, 1, 4, 8, 255,
        ]);
        b[46..54].copy_from_slice(&[0, 1, 2, 5, 17, 9, 7, 255]);
        b
    }

    fn value(b: &[u8], key: &str) -> String {
        describe_settings(b).into_iter().find(|s| s.0 == key).unwrap().1
    }

    #[test]
    fn describes_settings() {
        let b = sample_settings();
        for (key, expected) in [
            ("time-zone", "London (UTC+00:00)"),
            ("summer-time", "on"),
            ("clock-format", "12h"),
            ("date-format", "us"),
            ("distance-unit", "km"),
            ("language", "fr"),
            ("recording-interval", "10s"),
            ("off-track-alarm", "80m"),
            ("waypoint-alarm", "80m"),
            ("auto-off", "5min"),
            ("backlight-time", "5min"),
        ] {
            assert_eq!(value(&b, key), expected, "{}", key);
        }
        assert_eq!(recording_interval_s(&b), Some(10));
    }

    #[test]
    fn every_option_survives_and_touches_only_its_own_bits() {
        let original = sample_settings();
        for s in SETTINGS {
            for (name, _) in s.options {
                let mut b = original.clone();
                change_setting(&mut b, s.key, name).unwrap();
                assert_eq!(value(&b, s.key), *name);
                b[s.byte] ^= (b[s.byte] ^ original[s.byte]) & (mask(s) << s.shift);
                assert_eq!(b, original, "{} {}", s.key, name);
            }
        }
        let mut b = original.clone();
        assert!(change_setting(&mut b, "recording-interval", "3s").is_err());
        assert!(change_setting(&mut b, "volume", "on").is_err());
        assert_eq!(b, original);
    }

    #[test]
    fn time_zones_match_the_device_numbers() {
        // Numbers from CommonTimeZoneDataProvider.
        for (name, number) in [
            ("Almaty", 0),
            ("berlin", 8),
            ("US-Eastern", 67),
            ("Yerevan", 75),
            ("-14:00", 76),
            ("-02:30", 99),
            ("+00:00", 104),
            ("+05:30", 115),
            ("+14:00", 132),
        ] {
            assert_eq!(parse_time_zone(name), Some(number), "{}", name);
        }
        assert_eq!(parse_time_zone("Atlantis"), None);
        assert_eq!(time_zone_name(133), "unknown (133)");
    }

    #[test]
    fn describes_and_changes_pages() {
        let original = sample_profile();
        assert_eq!(profile_name(&original), "ABC");
        let (layout, values) = describe_page(&original, 3).unwrap();
        assert_eq!((layout, values.join(",").as_str()), (9, "gradient,ascent,altitude-graph"));
        assert_eq!(describe_page(&original, 4), None);

        let mut b = original.clone();
        change_page(&mut b, 4, 8, &["track", "speed", "clock"]).unwrap();
        assert_eq!(b[46..54], [8, 42, 1, 8, 17, 9, 7, 255]);
        switch_page_off(&mut b, 4).unwrap();
        assert_eq!(describe_page(&b, 4), None);

        let mut b = original.clone();
        assert!(change_page(&mut b, 2, 8, &["speed", "track", "clock"]).is_err());
        assert!(change_page(&mut b, 2, 8, &["speed"]).is_err());
        assert!(change_page(&mut b, 2, 5, &["speed"]).is_err());
        assert!(change_page(&mut b, 2, 1, &["sped"]).is_err());
        assert!(switch_page_off(&mut b, 1).is_err());
        assert_eq!(b, original);
    }

    #[test]
    fn decodes_totals_and_memory() {
        let words = |v: [u32; 6]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let t =
            decode_totals(&words([200, 10_000_000, 4_000_000, 50_000, -49_000i32 as u32, 60_000]));
        assert_eq!((t.activity_count, t.duration_s, t.distance_m), (200, 1_000_000, 4_000_000));
        assert_eq!((t.ascent_m, t.descent_m, t.calories), (50_000, 49_000, 60_000));
        let memory = words([271, 60_000, 120_000, 300_000, 600_000, 1_200_000]);
        assert_eq!(decode_memory(&memory, 5), (20, 300_000));
    }
}
