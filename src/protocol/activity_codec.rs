//! Decoder for recorded activities (logs) on ROX 7.0 and ROX 11.0.
//!
//! Layout taken from `Rox70Decoder.decodeCommonLogHeader` in SIGMA Data Center, which
//! `Rox110Decoder` reuses for the start of its longer header. Records likewise share their
//! first 48 bytes (`decodeLogEntry`, `decodePause`).

use crate::model::{ActivityPoint, ActivitySummary, DeviceDateTime};
use crate::time::clock_ms;

/// Header payload on ROX 7.0 (excluding the 3-byte frame header and checksum).
pub const LOG_HEADER_SIZE_ROX7: usize = 204;
/// Header payload on ROX 11.0; the first 204 bytes match ROX 7.0.
pub const LOG_HEADER_SIZE_ROX11: usize = 380;
pub const LOG_RECORD_SIZE_ROX7: usize = 48;
/// The first 48 bytes match ROX 7.0; the rest holds power, heart rate and cadence.
pub const LOG_RECORD_SIZE_ROX11: usize = 72;

/// Low two bits of a record's type byte.
const RECORD_KIND_MASK: u8 = 3;
const RECORD_POINT: u8 = 0;
const RECORD_PAUSE: u8 = 1;
const RECORD_RESUME: u8 = 2;
/// Set in a record's type byte when the device had a GPS position.
const RECORD_HAS_FIX: u8 = 4;

pub fn decode_log_header(buf: &[u8], number: usize) -> Result<ActivitySummary, String> {
    if buf.len() < LOG_HEADER_SIZE_ROX7 {
        return Err(format!(
            "Activity header too short: expected at least {} bytes, got {}",
            LOG_HEADER_SIZE_ROX7,
            buf.len()
        ));
    }
    let u16_at = |o: usize| u16::from_le_bytes([buf[o], buf[o + 1]]);
    let u32_at = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);

    Ok(ActivitySummary {
        number,
        sport_id: buf[17],
        start: DeviceDateTime {
            year: u16_at(40),
            month: buf[42],
            day: buf[43],
            hour: u16_at(44) as u8,
            minute: buf[46],
            second: buf[47],
        },
        duration_s: u32_at(56) / 10,             // stored in 1/10 s
        distance_m: u32_at(64) as f64 / 100.0,   // stored in cm
        avg_speed_kmh: u16_at(100) as f64 / 100.0,
        max_speed_kmh: u16_at(102) as f64 / 100.0,
        ascent_m: u32_at(112),
        descent_m: (u32_at(116) as i32).unsigned_abs(), // stored as a negative number
        record_count: u32_at(28),
        start_index: u16_at(32),
    })
}

/// Decode raw log records into track segments, starting a new segment after each pause.
/// Points recorded without a GPS position are left out.
pub fn decode_log_records(
    raw: &[u8],
    record_size: usize,
    start: &DeviceDateTime,
) -> Result<Vec<Vec<ActivityPoint>>, String> {
    let mut segments = vec![Vec::new()];
    let mut clock = clock_ms(start);
    for (i, r) in raw.chunks_exact(record_size).enumerate() {
        let u16_at = |o: usize| u16::from_le_bytes([r[o], r[o + 1]]);
        let i32_at = |o: usize| i32::from_le_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]]);
        match r[16] & RECORD_KIND_MASK {
            RECORD_POINT => {
                clock += r[17] as i64 * 100; // time since the previous record, in 1/10 s
                if r[16] & RECORD_HAS_FIX == 0 {
                    continue;
                }
                let sensor = |o: usize| r.get(o).copied().filter(|&v| v != 0);
                segments.last_mut().unwrap().push(ActivityPoint {
                    clock_ms: clock,
                    lat: i32_at(0) as f64 / 1e6,
                    lon: i32_at(4) as f64 / 1e6,
                    altitude_m: u16_at(20) as i16 as f64,
                    temperature_c: u16_at(44) as i16 as f64 / 10.0,
                    heart_rate: sensor(52),
                    cadence: sensor(53),
                });
            }
            // Holds the clock time at which the pause began; the recording's end is also a pause.
            RECORD_PAUSE => {}
            RECORD_RESUME => {
                clock = clock_ms(&DeviceDateTime {
                    year: u16_at(8),
                    month: r[10],
                    day: r[11],
                    hour: u16_at(12) as u8,
                    minute: r[14],
                    second: r[15],
                });
                segments.push(Vec::new());
            }
            _ => return Err(format!("Unknown type 0x{:02X} in activity record {}", r[16], i)),
        }
    }
    segments.retain(|s| !s.is_empty());
    Ok(segments)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Header of an invented ride (50 km, 2:46:40 h, 18 km/h).
    pub fn sample_header(size: usize) -> Vec<u8> {
        let mut b = vec![0u8; size];
        b[17] = 2;
        b[28..32].copy_from_slice(&100u32.to_le_bytes());
        b[32..34].copy_from_slice(&1000u16.to_le_bytes());
        b[40..42].copy_from_slice(&2024u16.to_le_bytes());
        b[42] = 5;
        b[43] = 1;
        b[44..46].copy_from_slice(&10u16.to_le_bytes());
        b[46] = 15;
        b[47] = 20;
        b[56..60].copy_from_slice(&100_008u32.to_le_bytes());
        b[64..68].copy_from_slice(&5_000_050u32.to_le_bytes());
        b[100..102].copy_from_slice(&1800u16.to_le_bytes());
        b[102..104].copy_from_slice(&4200u16.to_le_bytes());
        b[112..116].copy_from_slice(&600u32.to_le_bytes());
        b[116..120].copy_from_slice(&(-590i32).to_le_bytes());
        b
    }

    /// Track point 5.1 s after the previous record.
    pub fn sample_record(size: usize, kind: u8) -> Vec<u8> {
        let mut b = vec![0u8; size];
        b[0..4].copy_from_slice(&50_000_000i32.to_le_bytes());
        b[4..8].copy_from_slice(&(-8_500_000i32).to_le_bytes());
        b[16] = kind;
        b[17] = 51;
        b[20..22].copy_from_slice(&(-3i16).to_le_bytes());
        b[44..46].copy_from_slice(&(-25i16).to_le_bytes());
        if size == LOG_RECORD_SIZE_ROX11 {
            b[52] = 140;
        }
        b
    }

    fn sample_marker(kind: u8, minute: u8) -> Vec<u8> {
        let mut b = vec![0u8; LOG_RECORD_SIZE_ROX7];
        b[8..10].copy_from_slice(&2024u16.to_le_bytes());
        b[10] = 5;
        b[11] = 1;
        b[12] = 10;
        b[14] = minute;
        b[16] = kind;
        b
    }

    #[test]
    fn decodes_records_with_pause_and_missing_fix() {
        let start = decode_log_header(&sample_header(LOG_HEADER_SIZE_ROX7), 1).unwrap().start;
        let size = LOG_RECORD_SIZE_ROX7;
        let raw = [
            sample_record(size, 0), // no GPS position yet, but its time counts
            sample_record(size, 4),
            sample_marker(5, 16),
            sample_marker(6, 30),
            sample_record(size, 4),
            sample_marker(5, 31),
        ]
        .concat();
        let segments = decode_log_records(&raw, size, &start).unwrap();
        assert_eq!(segments.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
        let p = &segments[0][0];
        assert_eq!(p.clock_ms - clock_ms(&start), 10_200);
        assert_eq!((p.lat, p.lon), (50.0, -8.5));
        assert_eq!((p.altitude_m, p.temperature_c), (-3.0, -2.5));
        assert_eq!((p.heart_rate, p.cadence), (None, None));
        // Resumed at 10:30:00; the start was 10:15:20.
        assert_eq!(segments[1][0].clock_ms - clock_ms(&start), (14 * 60 + 40) * 1000 + 5100);

        assert!(decode_log_records(&sample_record(size, 7), size, &start).is_err());
    }

    #[test]
    fn decodes_rox11_sensor_values() {
        let start = decode_log_header(&sample_header(LOG_HEADER_SIZE_ROX11), 1).unwrap().start;
        let size = LOG_RECORD_SIZE_ROX11;
        let segments = decode_log_records(&sample_record(size, 4), size, &start).unwrap();
        assert_eq!(segments[0][0].heart_rate, Some(140));
        assert_eq!(segments[0][0].cadence, None);
    }

    #[test]
    fn decodes_log_header() {
        let a = decode_log_header(&sample_header(LOG_HEADER_SIZE_ROX7), 12).unwrap();
        assert_eq!(a.number, 12);
        assert_eq!(a.sport_id, 2);
        assert_eq!(a.start.to_string(), "2024-05-01 10:15");
        assert_eq!(a.duration_s, 10_000);
        assert_eq!(a.distance_m, 50_000.5);
        assert_eq!(a.avg_speed_kmh, 18.0);
        assert_eq!(a.max_speed_kmh, 42.0);
        assert_eq!((a.ascent_m, a.descent_m), (600, 590));
        assert_eq!((a.record_count, a.start_index), (100, 1000));
        // Distance / duration must agree with the device's own average speed.
        let kmh = a.distance_m / a.duration_s as f64 * 3.6;
        assert!((kmh - a.avg_speed_kmh).abs() < 0.05);
    }

    #[test]
    fn rejects_short_header() {
        assert!(decode_log_header(&[0; 100], 1).is_err());
    }
}
