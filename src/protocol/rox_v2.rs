//! USB-Serial protocol driver for **SIGMA ROX GPS 11.0** (`0x1D9D:0x1051`)
//! and **SIGMA ROX GPS 7.0** (`0x1D9D:0x1050`).
//!
//! Both models share identical handshake, track download/upload/delete, and waypoint commands.

use std::thread;
use std::time::Duration;

use crate::model::{ActivityPoint, ActivitySummary, DeviceInfo, DeviceModel, Route, RouteSummary, Waypoint};
use crate::protocol::activity_codec::{
    decode_log_header, decode_log_records, LOG_HEADER_SIZE_ROX11, LOG_HEADER_SIZE_ROX7,
    LOG_RECORD_SIZE_ROX11, LOG_RECORD_SIZE_ROX7,
};
use crate::protocol::frame::{drain, exchange, SerialTransport};
use crate::protocol::track_codec::{
    decode_padded_latin1, decode_track_header, decode_track_point, decode_waypoint_v2,
    encode_track_header, encode_track_point, encode_waypoint_v2, TRACK_HEADER_SIZE,
    TRACK_POINTS_PER_CHUNK, TRACK_POINT_SIZE, WAYPOINTS_PER_CHUNK_V2, WAYPOINT_SIZE_V2,
};

const CMD_PING: u8 = 17; // 0x11
const CMD_UNIT_INFO: u8 = 133; // 0x85
const CMD_GET_NUM_LOGS: u8 = 48; // 0x30
const CMD_GET_LOG_HEADER_ROX7: u8 = 49; // 0x31
const CMD_GET_LOG_DATA: u8 = 50; // 0x32 (do not confuse with 52, which deletes all logs)
const CMD_GET_LOG_HEADER_ROX11: u8 = 55; // 0x37
const CMD_GET_NUM_TRACKS: u8 = 64; // 0x40
const CMD_GET_TRACK_HEADER: u8 = 65; // 0x41
const CMD_GET_TRACK_DATA: u8 = 66; // 0x42
const CMD_SET_TRACK_DATA: u8 = 67; // 0x43
const CMD_DELETE_TRACK: u8 = 68; // 0x44
const CMD_GET_WAYPOINTS: u8 = 81; // 0x51
const CMD_SET_WAYPOINTS: u8 = 82; // 0x52

const RX_PING_LEN: usize = 4;
const RX_UNIT_INFO_LEN: usize = 120;
const RX_NUM_LOGS_LEN: usize = 6;
const RX_NUM_TRACKS_LEN: usize = 6;
const RX_TRACK_HEADER_LEN: usize = 3 + TRACK_HEADER_SIZE + 1; // 284
const RX_SET_TRACK_LEN: usize = 7;
const RX_SET_WAYPOINT_LEN: usize = 5;
const RX_DELETE_TRACK_LEN: usize = 5;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const CHUNK_PACE_DELAY: Duration = Duration::from_millis(100);

pub struct RoxV2Client<T: SerialTransport> {
    transport: T,
    model: DeviceModel,
    port_name: String,
    pace_delay: Duration,
}

impl<T: SerialTransport> RoxV2Client<T> {
    pub fn new(transport: T, model: DeviceModel, port_name: String) -> Self {
        Self {
            transport,
            model,
            port_name,
            pace_delay: CHUNK_PACE_DELAY,
        }
    }

    #[cfg(test)]
    pub fn with_pace_delay(mut self, delay: Duration) -> Self {
        self.pace_delay = delay;
        self
    }

    pub fn ping(&mut self) -> Result<(), String> {
        let rx = exchange(&mut self.transport, &[CMD_PING], RX_PING_LEN, DEFAULT_TIMEOUT)?;
        if rx[0] != CMD_PING {
            return Err(format!(
                "Unexpected ping response header byte: 0x{:02X} (expected 0x{:02X})",
                rx[0], CMD_PING
            ));
        }
        Ok(())
    }

    pub fn device_info(&mut self) -> Result<DeviceInfo, String> {
        self.ping()?;
        let rx = exchange(
            &mut self.transport,
            &[CMD_UNIT_INFO],
            RX_UNIT_INFO_LEN,
            DEFAULT_TIMEOUT,
        )?;
        // Strip 3-byte frame header and trailing 1-byte checksum.
        let payload = &rx[3..rx.len() - 1];
        // Verified from Rox110DSHandler.decodeUnitInformation:
        // serialNumber = payload[21..32] (11 bytes), softwareRevision = payload[70..87] (17 bytes).
        let serial_number = decode_padded_latin1(&payload[21..32]);
        let firmware_version = decode_padded_latin1(&payload[70..87]);
        Ok(DeviceInfo {
            model: self.model,
            serial_number,
            firmware_version,
            connection: self.port_name.clone(),
        })
    }

    pub fn list_routes(&mut self) -> Result<Vec<RouteSummary>, String> {
        let rx = exchange(
            &mut self.transport,
            &[CMD_GET_NUM_TRACKS],
            RX_NUM_TRACKS_LEN,
            DEFAULT_TIMEOUT,
        )?;
        let count = rx[3] as usize;
        let mut summaries = Vec::with_capacity(count);
        for idx in 0..count {
            let idx_le = (idx as u16).to_le_bytes();
            let hdr_rx = exchange(
                &mut self.transport,
                &[CMD_GET_TRACK_HEADER, idx_le[0], idx_le[1]],
                RX_TRACK_HEADER_LEN,
                DEFAULT_TIMEOUT,
            )?;
            let summary = decode_track_header(&hdr_rx[3..3 + TRACK_HEADER_SIZE])?;
            summaries.push(summary);
        }
        Ok(summaries)
    }

    /// List recorded activities, oldest first. Only reads log headers, never the full logs.
    pub fn list_activities(&mut self) -> Result<Vec<ActivitySummary>, String> {
        let count = self.activity_count()?;
        (1..=count).map(|number| self.activity(number)).collect()
    }

    pub fn activity_count(&mut self) -> Result<usize, String> {
        let rx = exchange(
            &mut self.transport,
            &[CMD_GET_NUM_LOGS],
            RX_NUM_LOGS_LEN,
            DEFAULT_TIMEOUT,
        )?;
        Ok(u16::from_le_bytes([rx[3], rx[4]]) as usize)
    }

    /// Read the header of one activity by its 1-based number.
    pub fn activity(&mut self, number: usize) -> Result<ActivitySummary, String> {
        let (cmd, header_size) = match self.model {
            DeviceModel::Rox7 => (CMD_GET_LOG_HEADER_ROX7, LOG_HEADER_SIZE_ROX7),
            _ => (CMD_GET_LOG_HEADER_ROX11, LOG_HEADER_SIZE_ROX11),
        };
        let idx_le = ((number - 1) as u16).to_le_bytes();
        let rx = exchange(
            &mut self.transport,
            &[cmd, idx_le[0], idx_le[1]],
            3 + header_size + 1,
            DEFAULT_TIMEOUT,
        )?;
        decode_log_header(&rx[3..3 + header_size], number)
    }

    /// Download the recorded track of an activity, split into segments at pauses.
    pub fn download_activity(
        &mut self,
        summary: &ActivitySummary,
    ) -> Result<Vec<Vec<ActivityPoint>>, String> {
        let record_size = match self.model {
            DeviceModel::Rox7 => LOG_RECORD_SIZE_ROX7,
            _ => LOG_RECORD_SIZE_ROX11,
        };
        // The device can't resend a single packet, so a transfer error means starting over once.
        let raw = self
            .read_log_records(summary, record_size)
            .or_else(|_| {
                drain(&mut self.transport);
                self.read_log_records(summary, record_size)
            })?;
        decode_log_records(&raw, record_size, &summary.start)
    }

    fn read_log_records(
        &mut self,
        summary: &ActivitySummary,
        record_size: usize,
    ) -> Result<Vec<u8>, String> {
        let total = summary.record_count as usize;
        let total_le = u16::try_from(total)
            .map_err(|_| format!("Activity {} has too many records ({})", summary.number, total))?
            .to_le_bytes();
        let start_le = summary.start_index.to_le_bytes();

        let mut raw: Vec<u8> = Vec::with_capacity(total * record_size);
        let mut session = 0;
        while raw.len() < total * record_size {
            let loaded = raw.len() / record_size;
            // ROX 7.0 alternates between 42 and 43 records per packet.
            let max_records = match self.model {
                DeviceModel::Rox7 => 42 + session % 2,
                _ => 28,
            };
            let records = max_records.min(total - loaded);
            let mode: u8 = if session == 0 { 1 } else { 2 };
            let rx = exchange(
                &mut self.transport,
                &[CMD_GET_LOG_DATA, mode, start_le[0], start_le[1], 0, 0, total_le[0], total_le[1]],
                9 + records * record_size + 1,
                DEFAULT_TIMEOUT,
            )?;
            // Bytes 3..9: session (top bit set on the last packet), first and last record number.
            // Only verified on ROX 7.0 hardware.
            let first = u16::from_le_bytes([rx[5], rx[6]]) as usize;
            if self.model == DeviceModel::Rox7 && first != loaded {
                return Err(format!(
                    "Device sent record {} of activity {} instead of {}",
                    first, summary.number, loaded
                ));
            }
            raw.extend_from_slice(&rx[9..rx.len() - 1]);
            session += 1;
        }
        Ok(raw)
    }

    pub fn download_route(&mut self, summary: &RouteSummary) -> Result<Route, String> {
        let download_id: u16 = summary
            .id
            .parse()
            .map_err(|_| format!("Invalid ROX route ID '{}'", summary.id))?;
        let id_le = download_id.to_le_bytes();

        let mut raw_points: Vec<u8> = Vec::with_capacity(summary.point_count * TRACK_POINT_SIZE);
        let mut session: usize = 0;

        loop {
            let loaded_pts = raw_points.len() / TRACK_POINT_SIZE;
            let remaining = summary.point_count.saturating_sub(loaded_pts);
            if remaining == 0 {
                break;
            }
            let expected_pts = remaining.min(TRACK_POINTS_PER_CHUNK);
            let mode: u8 = if session == 0 { 1 } else { 2 };
            let rx_len = 6 + TRACK_HEADER_SIZE + expected_pts * TRACK_POINT_SIZE;

            let rx = exchange(
                &mut self.transport,
                &[CMD_GET_TRACK_DATA, mode, id_le[0], id_le[1]],
                rx_len,
                DEFAULT_TIMEOUT,
            )?;
            let flags = u16::from_le_bytes([rx[3], rx[4]]);
            let is_last = (flags >> 15) == 1;
            raw_points.extend_from_slice(&rx[5 + TRACK_HEADER_SIZE..rx.len() - 1]);
            session += 1;
            if is_last {
                break;
            }
        }

        let mut points = Vec::with_capacity(raw_points.len() / TRACK_POINT_SIZE);
        let mut poi_count = 0usize;
        for chunk in raw_points.chunks_exact(TRACK_POINT_SIZE) {
            let pt = decode_track_point(chunk)?;
            if pt.waypoint_index != 0 {
                poi_count += 1;
            }
            points.push(pt);
        }

        // Download waypoints if any track point references one.
        let mut waypoints = Vec::new();
        if poi_count > 0 {
            let mut raw_wps = Vec::with_capacity(poi_count * WAYPOINT_SIZE_V2);
            let mut wp_session = 0usize;
            let mut remaining_pois = poi_count;
            while remaining_pois > 0 {
                let batch = remaining_pois.min(WAYPOINTS_PER_CHUNK_V2);
                let mode: u8 = if wp_session == 0 { 1 } else { 2 };
                let rx_len = 10 + batch * WAYPOINT_SIZE_V2;
                let rx = exchange(
                    &mut self.transport,
                    &[CMD_GET_WAYPOINTS, mode, id_le[0], id_le[1]],
                    rx_len,
                    DEFAULT_TIMEOUT,
                )?;
                let flags = u16::from_le_bytes([rx[3], rx[4]]);
                let is_last = (flags >> 15) == 1;
                raw_wps.extend_from_slice(&rx[9..rx.len() - 1]);
                remaining_pois = remaining_pois.saturating_sub(WAYPOINTS_PER_CHUNK_V2);
                wp_session += 1;
                if is_last {
                    break;
                }
            }
            for chunk in raw_wps.chunks_exact(WAYPOINT_SIZE_V2) {
                waypoints.push(decode_waypoint_v2(chunk)?);
            }
        }

        Ok(Route {
            id: summary.id.clone(),
            name: summary.name.clone(),
            description: summary.description.clone(),
            distance_m: summary.distance_m,
            ascent_m: summary.ascent_m,
            descent_m: summary.descent_m,
            rating: summary.rating,
            guid: summary.guid.clone(),
            modified_ms: summary.modified_ms,
            points,
            waypoints,
        })
    }

    pub fn upload_route(&mut self, route: &Route) -> Result<String, String> {
        if route.points.is_empty() {
            return Err("Cannot upload an empty route".into());
        }
        if route.points.len() > 2000 {
            return Err(format!(
                "Route has {} points; ROX 7.0/11.0 supports at most 2000 points",
                route.points.len()
            ));
        }

        let header = encode_track_header(route);
        let mut all_point_bytes = Vec::with_capacity(route.points.len() * TRACK_POINT_SIZE);
        for pt in &route.points {
            all_point_bytes.extend_from_slice(&encode_track_point(pt));
        }

        let chunk_byte_len = TRACK_POINTS_PER_CHUNK * TRACK_POINT_SIZE;
        let total_chunks = all_point_bytes.len().div_ceil(chunk_byte_len);
        let mut assigned_download_id: u16 = 0;

        for (session, chunk) in all_point_bytes.chunks(chunk_byte_len).enumerate() {
            let is_last = session + 1 == total_chunks;
            let session_word: u16 = if is_last {
                (session as u16) | 0x8000
            } else {
                session as u16
            };
            let sess_le = session_word.to_le_bytes();

            let mut payload = Vec::with_capacity(3 + TRACK_HEADER_SIZE + chunk.len());
            payload.push(CMD_SET_TRACK_DATA);
            payload.extend_from_slice(&sess_le);
            payload.extend_from_slice(&header);
            payload.extend_from_slice(chunk);

            let rx = exchange(
                &mut self.transport,
                &payload,
                RX_SET_TRACK_LEN,
                DEFAULT_TIMEOUT,
            )?;
            let status = rx[3];
            match status {
                5 if !is_last => {
                    if !self.pace_delay.is_zero() {
                        thread::sleep(self.pace_delay);
                    }
                }
                0 if is_last => {
                    assigned_download_id = u16::from_le_bytes([rx[4], rx[5]]);
                }
                other => {
                    return Err(format!(
                        "Device rejected track chunk {}/{} with status code {}",
                        session + 1,
                        total_chunks,
                        other
                    ));
                }
            }
        }

        // Upload waypoints if present.
        if !route.waypoints.is_empty() {
            let dl_le = assigned_download_id.to_le_bytes();
            let total_wps_le = (route.waypoints.len() as u16).to_le_bytes();
            let wp_chunks: Vec<&[Waypoint]> =
                route.waypoints.chunks(WAYPOINTS_PER_CHUNK_V2).collect();

            for (session, chunk) in wp_chunks.iter().enumerate() {
                let is_last = session + 1 == wp_chunks.len();
                let session_word: u16 = if is_last {
                    (session as u16) | 0x8000
                } else {
                    session as u16
                };
                let sess_le = session_word.to_le_bytes();

                let mut payload =
                    Vec::with_capacity(7 + chunk.len() * WAYPOINT_SIZE_V2);
                payload.push(CMD_SET_WAYPOINTS);
                payload.extend_from_slice(&sess_le);
                payload.extend_from_slice(&dl_le);
                payload.extend_from_slice(&total_wps_le);
                for wp in *chunk {
                    payload.extend_from_slice(&encode_waypoint_v2(wp, assigned_download_id));
                }

                let rx = exchange(
                    &mut self.transport,
                    &payload,
                    RX_SET_WAYPOINT_LEN,
                    DEFAULT_TIMEOUT,
                )?;
                let status = rx[3];
                if !((status == 5 && !is_last) || (status == 0 && is_last)) {
                    return Err(format!(
                        "Device rejected waypoint chunk {}/{} with status code {}",
                        session + 1,
                        wp_chunks.len(),
                        status
                    ));
                }
            }
        }

        Ok(assigned_download_id.to_string())
    }

    pub fn delete_route(&mut self, id: &str) -> Result<(), String> {
        let download_id: u16 = id
            .parse()
            .map_err(|_| format!("Invalid numeric route ID '{}'", id))?;
        let id_le = download_id.to_le_bytes();
        let rx = exchange(
            &mut self.transport,
            &[CMD_DELETE_TRACK, id_le[0], id_le[1]],
            RX_DELETE_TRACK_LEN,
            DEFAULT_TIMEOUT,
        )?;
        if rx[3] != 0 {
            return Err(format!(
                "Device rejected delete for route {} with status code {}",
                id, rx[3]
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RoutePoint;
    use crate::protocol::frame::{is_valid_checksum, xor_checksum};
    use std::collections::VecDeque;

    struct MockRox11 {
        rx_queue: VecDeque<u8>,
        stored: Vec<(u16, [u8; TRACK_HEADER_SIZE], Vec<u8>, Vec<[u8; WAYPOINT_SIZE_V2]>)>,
        in_progress_pts: Vec<u8>,
        in_progress_hdr: Option<[u8; TRACK_HEADER_SIZE]>,
        in_progress_wps: Vec<[u8; WAYPOINT_SIZE_V2]>,
        logs: Vec<Vec<u8>>,
        log_records: Vec<Vec<u8>>,
        log_pos: usize,
        log_session: usize,
        corrupt_log_packets: usize,
    }

    impl MockRox11 {
        fn new() -> Self {
            Self {
                rx_queue: VecDeque::new(),
                stored: Vec::new(),
                in_progress_pts: Vec::new(),
                in_progress_hdr: None,
                in_progress_wps: Vec::new(),
                logs: Vec::new(),
                log_records: Vec::new(),
                log_pos: 0,
                log_session: 0,
                corrupt_log_packets: 0,
            }
        }

        fn push_reply(&mut self, hdr0: u8, body: &[u8]) {
            let len = body.len() as u16;
            let mut pkt = Vec::with_capacity(body.len() + 4);
            pkt.push(hdr0);
            pkt.push((len >> 8) as u8);
            pkt.push((len & 0xFF) as u8);
            pkt.extend_from_slice(body);
            let chk = xor_checksum(&pkt[1..]);
            pkt.push(chk);
            self.rx_queue.extend(pkt);
        }
    }

    impl SerialTransport for MockRox11 {
        fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
            assert_eq!(data[0], 0x02);
            assert!(is_valid_checksum(data));
            let cmd = data[3];
            match cmd {
                CMD_PING => self.push_reply(CMD_PING, &[]),
                CMD_UNIT_INFO => {
                    let mut body = vec![0u8; 116];
                    body[21..32].copy_from_slice(b"ROX11000001");
                    body[70..80].copy_from_slice(b"F-ROX-1.08");
                    self.push_reply(CMD_UNIT_INFO, &body);
                }
                CMD_GET_NUM_LOGS => {
                    let cnt = self.logs.len() as u16;
                    self.push_reply(CMD_GET_NUM_LOGS, &cnt.to_le_bytes());
                }
                CMD_GET_LOG_HEADER_ROX7 | CMD_GET_LOG_HEADER_ROX11 => {
                    let idx = u16::from_le_bytes([data[4], data[5]]) as usize;
                    let hdr = self.logs[idx].clone();
                    self.push_reply(cmd, &hdr);
                }
                CMD_GET_LOG_DATA => {
                    if data[4] == 1 {
                        (self.log_pos, self.log_session) = (0, 0);
                    }
                    assert_eq!(u16::from_le_bytes([data[5], data[6]]), 1000);
                    let total = self.log_records.len();
                    assert_eq!(u16::from_le_bytes([data[9], data[10]]) as usize, total);
                    let max = match self.log_records[0].len() {
                        LOG_RECORD_SIZE_ROX7 => 42 + self.log_session % 2,
                        _ => 28,
                    };
                    let (first, end) = (self.log_pos, (self.log_pos + max).min(total));
                    let mut body = (self.log_session as u16).to_le_bytes().to_vec();
                    body.extend_from_slice(&(first as u16).to_le_bytes());
                    body.extend_from_slice(&(end as u16 - 1).to_le_bytes());
                    body.extend(self.log_records[first..end].concat());
                    (self.log_pos, self.log_session) = (end, self.log_session + 1);
                    self.push_reply(CMD_GET_LOG_DATA, &body);
                    if self.log_session == 2 && self.corrupt_log_packets > 0 {
                        self.corrupt_log_packets -= 1;
                        self.rx_queue[20] ^= 1;
                    }
                }
                CMD_GET_NUM_TRACKS => {
                    let cnt = self.stored.len() as u16;
                    self.push_reply(CMD_GET_NUM_TRACKS, &cnt.to_le_bytes());
                }
                CMD_GET_TRACK_HEADER => {
                    let idx = u16::from_le_bytes([data[4], data[5]]) as usize;
                    let hdr = self.stored[idx].1;
                    self.push_reply(CMD_GET_TRACK_HEADER, &hdr);
                }
                CMD_GET_TRACK_DATA => {
                    let mode = data[4];
                    let dl_id = u16::from_le_bytes([data[5], data[6]]);
                    let item = self.stored.iter().find(|t| t.0 == dl_id).unwrap().clone();
                    let chunk_sz = TRACK_POINTS_PER_CHUNK * TRACK_POINT_SIZE;
                    let chunk_idx = if mode == 1 { 0 } else { 1 };
                    let start = chunk_idx * chunk_sz;
                    let end = (start + chunk_sz).min(item.2.len());
                    let is_last = end == item.2.len();
                    let flags: u16 = if is_last { (chunk_idx as u16) | 0x8000 } else { chunk_idx as u16 };
                    let mut body = Vec::new();
                    body.extend_from_slice(&flags.to_le_bytes());
                    body.extend_from_slice(&item.1);
                    body.extend_from_slice(&item.2[start..end]);
                    self.push_reply(CMD_GET_TRACK_DATA, &body);
                }
                CMD_GET_WAYPOINTS => {
                    let dl_id = u16::from_le_bytes([data[5], data[6]]);
                    let item = self.stored.iter().find(|t| t.0 == dl_id).unwrap().clone();
                    let flags: u16 = 0x8000;
                    let mut body = Vec::new();
                    body.extend_from_slice(&flags.to_le_bytes());
                    body.extend_from_slice(&[0u8; 4]);
                    for wp in &item.3 {
                        body.extend_from_slice(wp);
                    }
                    self.push_reply(CMD_GET_WAYPOINTS, &body);
                }
                CMD_SET_TRACK_DATA => {
                    let sess = u16::from_le_bytes([data[4], data[5]]);
                    let is_last = (sess & 0x8000) != 0;
                    let mut hdr = [0u8; TRACK_HEADER_SIZE];
                    hdr.copy_from_slice(&data[6..6 + TRACK_HEADER_SIZE]);
                    self.in_progress_hdr = Some(hdr);
                    self.in_progress_pts
                        .extend_from_slice(&data[6 + TRACK_HEADER_SIZE..data.len() - 1]);
                    if is_last {
                        let new_id = (self.stored.len() + 1) as u16;
                        let mut final_hdr = self.in_progress_hdr.take().unwrap();
                        final_hdr[66..68].copy_from_slice(&new_id.to_le_bytes());
                        let pts = std::mem::take(&mut self.in_progress_pts);
                        self.stored.push((new_id, final_hdr, pts, Vec::new()));
                        let id_le = new_id.to_le_bytes();
                        self.push_reply(CMD_SET_TRACK_DATA, &[0, id_le[0], id_le[1]]);
                    } else {
                        self.push_reply(CMD_SET_TRACK_DATA, &[5, 0, 0]);
                    }
                }
                CMD_SET_WAYPOINTS => {
                    let sess = u16::from_le_bytes([data[4], data[5]]);
                    let is_last = (sess & 0x8000) != 0;
                    let dl_id = u16::from_le_bytes([data[6], data[7]]);
                    let raw = &data[10..data.len() - 1];
                    for c in raw.chunks_exact(WAYPOINT_SIZE_V2) {
                        let mut arr = [0u8; WAYPOINT_SIZE_V2];
                        arr.copy_from_slice(c);
                        self.in_progress_wps.push(arr);
                    }
                    if is_last {
                        let wps = std::mem::take(&mut self.in_progress_wps);
                        if let Some(t) = self.stored.iter_mut().find(|t| t.0 == dl_id) {
                            t.3 = wps;
                        }
                        self.push_reply(CMD_SET_WAYPOINTS, &[0]);
                    } else {
                        self.push_reply(CMD_SET_WAYPOINTS, &[5]);
                    }
                }
                CMD_DELETE_TRACK => {
                    let dl_id = u16::from_le_bytes([data[4], data[5]]);
                    self.stored.retain(|t| t.0 != dl_id);
                    self.push_reply(CMD_DELETE_TRACK, &[0]);
                }
                other => panic!("Unexpected command 0x{:02X}", other),
            }
            Ok(())
        }

        fn read_exact_timeout(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<(), String> {
            for b in buf.iter_mut() {
                *b = self.rx_queue.pop_front().ok_or("Mock buffer underflow")?;
            }
            Ok(())
        }

        fn flush_input(&mut self) -> Result<(), String> {
            self.rx_queue.clear();
            Ok(())
        }
    }

    #[test]
    fn lists_activities_on_rox7_and_rox11() {
        use crate::protocol::activity_codec::tests::sample_header;
        for (model, size) in [
            (DeviceModel::Rox7, LOG_HEADER_SIZE_ROX7),
            (DeviceModel::Rox11, LOG_HEADER_SIZE_ROX11),
        ] {
            let mut mock = MockRox11::new();
            // More than 255 logs exercises the 16-bit count and index.
            mock.logs = vec![sample_header(size); 300];
            mock.logs[299][17] = 1;
            let mut client = RoxV2Client::new(mock, model, "mock".into());
            let list = client.list_activities().unwrap();
            assert_eq!(list.len(), 300);
            assert_eq!((list[0].number, list[0].sport_id), (1, 2));
            assert_eq!((list[299].number, list[299].sport_id), (300, 1));
        }
    }

    #[test]
    fn downloads_activity_and_restarts_after_transfer_error() {
        use crate::protocol::activity_codec::tests::{sample_header, sample_record};
        for (model, header_size, record_size) in [
            (DeviceModel::Rox7, LOG_HEADER_SIZE_ROX7, LOG_RECORD_SIZE_ROX7),
            (DeviceModel::Rox11, LOG_HEADER_SIZE_ROX11, LOG_RECORD_SIZE_ROX11),
        ] {
            for (corrupt, ok) in [(0, true), (1, true), (2, false)] {
                let mut mock = MockRox11::new();
                mock.logs = vec![sample_header(header_size)];
                mock.log_records = vec![sample_record(record_size, 4); 100];
                mock.corrupt_log_packets = corrupt;
                let mut client = RoxV2Client::new(mock, model, "mock".into());
                assert_eq!(client.activity_count().unwrap(), 1);
                let summary = client.activity(1).unwrap();
                let result = client.download_activity(&summary);
                assert_eq!(result.is_ok(), ok);
                if let Ok(segments) = result {
                    assert_eq!(segments.len(), 1);
                    assert_eq!(segments[0].len(), 100);
                }
            }
        }
    }

    #[test]
    fn full_rox11_upload_list_download_delete_roundtrip() {
        let mock = MockRox11::new();
        let mut client = RoxV2Client::new(mock, DeviceModel::Rox11, "mock".into())
            .with_pace_delay(Duration::ZERO);

        let info = client.device_info().unwrap();
        assert_eq!(info.serial_number, "ROX11000001");
        assert_eq!(info.firmware_version, "F-ROX-1.08");

        // Build a 250-point route (spans 2 chunks of 168 points!) with 1 waypoint.
        let points: Vec<RoutePoint> = (0..250)
            .map(|i| RoutePoint {
                lat: 48.1 + i as f64 * 0.0002,
                lon: 11.5 + i as f64 * 0.0002,
                altitude_m: 500.0 + (i % 40) as f64,
                waypoint_index: 0,
            })
            .collect();
        let mut route = Route {
            id: String::new(),
            name: "Two Chunk Loop".into(),
            description: "Multi-chunk test".into(),
            distance_m: 0.0,
            ascent_m: 0,
            descent_m: 0,
            rating: 3,
            guid: String::new(),
            modified_ms: 1_735_000_000_000,
            points,
            waypoints: vec![Waypoint {
                lat: 48.12,
                lon: 11.52,
                name: "Water Fountain".into(),
                category_id: 2,
                index: 1,
            }],
        };
        route.finalize_for_upload(2000);

        let new_id = client.upload_route(&route).unwrap();
        assert_eq!(new_id, "1");

        let list = client.list_routes().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Two Chunk Loop");
        assert_eq!(list[0].point_count, 250);

        let downloaded = client.download_route(&list[0]).unwrap();
        assert_eq!(downloaded.points.len(), 250);
        assert_eq!(downloaded.waypoints.len(), 1);
        assert_eq!(downloaded.waypoints[0].name, "Water Fountain");

        client.delete_route(&new_id).unwrap();
        assert!(client.list_routes().unwrap().is_empty());
    }
}
