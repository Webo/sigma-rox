//! Decoder for recorded activities (logs) on ROX 7.0 and ROX 11.0.
//!
//! Layout taken from `Rox70Decoder.decodeCommonLogHeader` in SIGMA Data Center, which
//! `Rox110Decoder` reuses for the start of its longer header. Records likewise share their
//! first 48 bytes (`decodeLogEntry`, `decodePause`).

use crate::model::{ActivityPoint, ActivitySummary, DeviceDateTime, Lap, LapRange, SlopeStats};
use crate::time::clock_ms;

/// Header payload on ROX 7.0 (excluding the 3-byte frame header and checksum).
pub const LOG_HEADER_SIZE_ROX7: usize = 204;
/// Header payload on ROX 11.0; the first 204 bytes match ROX 7.0.
pub const LOG_HEADER_SIZE_ROX11: usize = 380;
pub const LOG_RECORD_SIZE_ROX7: usize = 48;
/// The first 48 bytes match ROX 7.0; the rest holds power, heart rate and cadence.
pub const LOG_RECORD_SIZE_ROX11: usize = 72;

/// Lap entry on ROX 7.0.
pub const LAP_SIZE: usize = 56;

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
    let i16_at = |o: usize| u16_at(o) as i16;
    let u32_at = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    // Uphill and downhill values are interleaved, but not in the same order everywhere.
    let slope = |time, distance, speed, gradients: [usize; 2], rates: [usize; 2]| SlopeStats {
        duration_s: u32_at(time) / 10,
        distance_m: u32_at(distance) as f64 / 100.0,
        avg_speed_kmh: u16_at(speed) as f64 / 100.0,
        avg_gradient_pct: i16_at(gradients[0]),
        max_gradient_pct: i16_at(gradients[1]),
        avg_climb_rate: i16_at(rates[0]),
        max_climb_rate: i16_at(rates[1]),
    };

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
        duration_s: u32_at(56) / 10,           // stored in 1/10 s
        distance_m: u32_at(64) as f64 / 100.0, // stored in cm
        avg_speed_kmh: u16_at(100) as f64 / 100.0,
        max_speed_kmh: u16_at(102) as f64 / 100.0,
        ascent_m: u32_at(112),
        descent_m: (u32_at(116) as i32).unsigned_abs(), // stored as a negative number
        record_count: u32_at(28),
        start_index: u16_at(32),
        guid: buf[..16].try_into().unwrap(),
        calories: u32_at(124),
        elapsed_s: u32_at(60) / 10,
        avg_altitude_m: i16_at(120),
        max_altitude_m: i16_at(122),
        avg_temperature_c: i16_at(128) as f64 / 10.0,
        min_temperature_c: i16_at(130) as f64 / 10.0,
        max_temperature_c: i16_at(132) as f64 / 10.0,
        uphill: slope(84, 92, 104, [138, 140], [148, 156]),
        downhill: slope(88, 96, 108, [134, 136], [150, 158]),
        manual_laps: LapRange { start_index: u32_at(24), count: u16_at(18) },
        auto_laps: LapRange { start_index: u32_at(68), count: u16_at(20) },
    })
}

/// An activity as stored on the device. It can be kept in a file, which loses nothing, and
/// converted later.
#[derive(Debug, Clone, PartialEq)]
pub struct RawActivity {
    pub header: Vec<u8>,
    pub records: Vec<u8>,
    /// Empty on ROX 11.0, whose laps can't be read yet.
    pub manual_laps: Vec<u8>,
    pub auto_laps: Vec<u8>,
}

const RAW_FILE_MAGIC: &[u8] = b"ROXLOG1\n";

impl RawActivity {
    pub fn summary(&self, number: usize) -> Result<ActivitySummary, String> {
        decode_log_header(&self.header, number)
    }

    pub fn segments(&self) -> Result<Vec<Vec<ActivityPoint>>, String> {
        let record_size = match self.header.len() {
            LOG_HEADER_SIZE_ROX11 => LOG_RECORD_SIZE_ROX11,
            _ => LOG_RECORD_SIZE_ROX7,
        };
        decode_log_records(&self.records, record_size, &self.summary(0)?.start)
    }

    /// File contents: a marker, then each block preceded by its length.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = RAW_FILE_MAGIC.to_vec();
        for block in [&self.header, &self.records, &self.manual_laps, &self.auto_laps] {
            out.extend_from_slice(&(block.len() as u32).to_le_bytes());
            out.extend_from_slice(block);
        }
        out
    }

    /// Parse and check a file, so that a truncated one is never taken for a complete copy.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        const DAMAGED: &str = "Not a complete .roxlog file";
        let mut rest = bytes.strip_prefix(RAW_FILE_MAGIC).ok_or(DAMAGED)?;
        let mut blocks = Vec::new();
        for _ in 0..4 {
            let (len, tail) = rest.split_first_chunk::<4>().ok_or(DAMAGED)?;
            let len = u32::from_le_bytes(*len) as usize;
            if tail.len() < len {
                return Err(DAMAGED.into());
            }
            blocks.push(tail[..len].to_vec());
            rest = &tail[len..];
        }
        let [header, records, manual_laps, auto_laps]: [Vec<u8>; 4] = blocks.try_into().unwrap();
        let raw = Self { header, records, manual_laps, auto_laps };
        let summary = raw.summary(0)?;
        let is_rox11 = raw.header.len() == LOG_HEADER_SIZE_ROX11;
        let record_size = if is_rox11 { LOG_RECORD_SIZE_ROX11 } else { LOG_RECORD_SIZE_ROX7 };
        let laps_complete = is_rox11
            || raw.manual_laps.len() == summary.manual_laps.count as usize * LAP_SIZE
                && raw.auto_laps.len() == summary.auto_laps.count as usize * LAP_SIZE;
        let complete = raw.records.len() == summary.record_count as usize * record_size;
        if !rest.is_empty() || !complete || !laps_complete {
            return Err(DAMAGED.into());
        }
        Ok(raw)
    }
}

/// Decode raw lap entries (`Rox70Decoder.decodeLap`), whose values cover that lap only.
pub fn decode_laps(raw: &[u8]) -> Vec<Lap> {
    raw.chunks_exact(LAP_SIZE)
        .map(|b| {
            let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
            let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            Lap {
                duration_ms: u32_at(24) as i64 * 100,
                distance_m: u32_at(28) as f64 / 100.0,
                avg_speed_kmh: u16_at(20) as f64 / 100.0,
                max_speed_kmh: u16_at(22) as f64 / 100.0,
                ascent_m: u32_at(32),
                descent_m: (u32_at(36) as i32).unsigned_abs(),
                calories: u32_at(44),
            }
        })
        .collect()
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
    let (mut timer, mut distance_cm) = (0i64, 0u64);
    for (i, r) in raw.chunks_exact(record_size).enumerate() {
        let u16_at = |o: usize| u16::from_le_bytes([r[o], r[o + 1]]);
        let i32_at = |o: usize| i32::from_le_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]]);
        match r[16] & RECORD_KIND_MASK {
            RECORD_POINT => {
                clock += r[17] as i64 * 100; // time since the previous record, in 1/10 s
                timer += r[17] as i64 * 100;
                distance_cm += i32_at(24) as u32 as u64;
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
                    speed_kmh: u16_at(22) as f64 / 100.0,
                    timer_ms: timer,
                    distance_m: distance_cm as f64 / 100.0,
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
        b[0] = 7;
        b[18] = 2;
        b[24..28].copy_from_slice(&50u32.to_le_bytes());
        b[60..64].copy_from_slice(&100_008u32.to_le_bytes());
        b[84..88].copy_from_slice(&40_000u32.to_le_bytes());
        b[88..92].copy_from_slice(&30_000u32.to_le_bytes());
        b[92..96].copy_from_slice(&1_300_025u32.to_le_bytes());
        b[104..106].copy_from_slice(&1170u16.to_le_bytes());
        b[124..128].copy_from_slice(&800u32.to_le_bytes());
        for (at, v) in
            [(120, 210), (122, 340), (128, 205), (134, -5), (136, -14), (138, 4), (140, 12)]
        {
            b[at..at + 2].copy_from_slice(&(v as i16).to_le_bytes());
        }
        b
    }

    /// Track point 5.1 s after the previous record.
    pub fn sample_record(size: usize, kind: u8) -> Vec<u8> {
        let mut b = vec![0u8; size];
        b[0..4].copy_from_slice(&50_000_000i32.to_le_bytes());
        b[4..8].copy_from_slice(&(-8_500_000i32).to_le_bytes());
        b[16] = kind;
        b[17] = 51;
        b[22..24].copy_from_slice(&1800u16.to_le_bytes());
        b[24..28].copy_from_slice(&2550u32.to_le_bytes());
        b[20..22].copy_from_slice(&(-3i16).to_le_bytes());
        b[44..46].copy_from_slice(&(-25i16).to_le_bytes());
        if size == LOG_RECORD_SIZE_ROX11 {
            b[52] = 140;
        }
        b
    }

    pub fn sample_lap(tenths: u32, cm: u32) -> Vec<u8> {
        let mut b = vec![0u8; LAP_SIZE];
        b[20..22].copy_from_slice(&1800u16.to_le_bytes());
        b[22..24].copy_from_slice(&3500u16.to_le_bytes());
        b[24..28].copy_from_slice(&tenths.to_le_bytes());
        b[28..32].copy_from_slice(&cm.to_le_bytes());
        b[32..36].copy_from_slice(&50u32.to_le_bytes());
        b[36..40].copy_from_slice(&(-40i32).to_le_bytes());
        b[44..48].copy_from_slice(&150u32.to_le_bytes());
        b
    }

    pub fn sample_marker(kind: u8, minute: u8) -> Vec<u8> {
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
        // Records without a position still count toward time and distance; pauses don't.
        assert_eq!((p.speed_kmh, p.timer_ms, p.distance_m), (18.0, 10_200, 51.0));
        let last = &segments[1][0];
        assert_eq!((last.timer_ms, last.distance_m), (15_300, 76.5));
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
        assert_eq!((a.guid[0], a.calories, a.elapsed_s), (7, 800, 10_000));
        assert_eq!((a.avg_altitude_m, a.max_altitude_m, a.avg_temperature_c), (210, 340, 20.5));
        assert_eq!((a.uphill.duration_s, a.downhill.duration_s), (4000, 3000));
        assert_eq!((a.uphill.distance_m, a.uphill.avg_speed_kmh), (13_000.25, 11.7));
        assert_eq!((a.uphill.avg_gradient_pct, a.uphill.max_gradient_pct), (4, 12));
        assert_eq!((a.downhill.avg_gradient_pct, a.downhill.max_gradient_pct), (-5, -14));
        assert_eq!(a.manual_laps, LapRange { start_index: 50, count: 2 });
        assert_eq!(a.auto_laps.count, 0);
        // Distance / duration must agree with the device's own average speed.
        let kmh = a.distance_m / a.duration_s as f64 * 3.6;
        assert!((kmh - a.avg_speed_kmh).abs() < 0.05);
    }

    #[test]
    fn decodes_lap() {
        // A 10 km lap.
        let laps = decode_laps(&sample_lap(20_000, 1_000_050));
        assert_eq!(laps.len(), 1);
        let l = &laps[0];
        assert_eq!((l.duration_ms, l.distance_m), (2_000_000, 10_000.5));
        assert_eq!((l.avg_speed_kmh, l.max_speed_kmh), (18.0, 35.0));
        assert_eq!((l.ascent_m, l.descent_m, l.calories), (50, 40, 150));
    }

    #[test]
    fn raw_file_roundtrip_detects_damage() {
        let raw = RawActivity {
            header: sample_header(LOG_HEADER_SIZE_ROX7),
            records: sample_record(LOG_RECORD_SIZE_ROX7, 4).repeat(100),
            manual_laps: [sample_lap(1, 2), sample_lap(3, 4)].concat(),
            auto_laps: Vec::new(),
        };
        let bytes = raw.to_bytes();
        assert_eq!(RawActivity::from_bytes(&bytes).unwrap(), raw);
        assert_eq!(raw.segments().unwrap()[0].len(), 100);
        assert!(RawActivity::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        assert!(RawActivity::from_bytes(b"").is_err());
        let missing_record = RawActivity { records: raw.records[48..].to_vec(), ..raw.clone() };
        assert!(RawActivity::from_bytes(&missing_record.to_bytes()).is_err());
        let missing_lap = RawActivity { manual_laps: sample_lap(1, 2), ..raw };
        assert!(RawActivity::from_bytes(&missing_lap.to_bytes()).is_err());
    }

    #[test]
    fn rejects_short_header() {
        assert!(decode_log_header(&[0; 100], 1).is_err());
    }
}
