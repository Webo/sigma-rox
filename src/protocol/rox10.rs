//! USB-Serial protocol driver for **SIGMA ROX 10.0 GPS** (`0x0483:0x5740`).
//!
//! Uses the same 19200 8N1 serial link, XOR framing, 280-byte track header, and 12-byte track point
//! format as ROX 7.0/11.0, with ROX 10.0 command opcodes (`0x9C`, `0x94`/`0x9E`, `0x99`, `0xA4`/`0xA8`, `0xA5`).

use std::thread;
use std::time::Duration;

use crate::model::{DeviceInfo, DeviceModel, Route, RouteSummary};
use crate::protocol::frame::{exchange, SerialTransport};
use crate::protocol::track_codec::{
    decode_padded_latin1, decode_track_header, decode_track_point, encode_track_header,
    encode_track_point, TRACK_HEADER_SIZE, TRACK_POINTS_PER_CHUNK, TRACK_POINT_SIZE,
};

const CMD_PING: u8 = 17; // 0x11
const CMD_UNIT_INFO: u8 = 133; // 0x85
const CMD_GET_NUM_TRACKS: u8 = 156; // 0x9C
const CMD_GET_TRACK_HEADER_FIRST: u8 = 148; // 0x94
const CMD_GET_TRACK_HEADER_NEXT: u8 = 158; // 0x9E
const CMD_GET_TRACK_DATA: u8 = 153; // 0x99
const CMD_SET_TRACK_FIRST: u8 = 164; // 0xA4
const CMD_SET_TRACK_NEXT: u8 = 168; // 0xA8
const CMD_DELETE_TRACKS: u8 = 165; // 0xA5

const RX_PING_LEN: usize = 4;
const RX_UNIT_INFO_LEN: usize = 66;
const RX_NUM_TRACKS_LEN: usize = 5;
const RX_ACK_LEN: usize = 4;
const HEADERS_PER_BATCH: usize = 5;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const CHUNK_PACE_DELAY: Duration = Duration::from_millis(100);

pub struct Rox10Client<T: SerialTransport> {
    transport: T,
    port_name: String,
    pace_delay: Duration,
}

impl<T: SerialTransport> Rox10Client<T> {
    pub fn new(transport: T, port_name: String) -> Self {
        Self {
            transport,
            port_name,
            pace_delay: CHUNK_PACE_DELAY,
        }
    }

    pub fn ping(&mut self) -> Result<(), String> {
        let rx = exchange(&mut self.transport, &[CMD_PING], RX_PING_LEN, DEFAULT_TIMEOUT)?;
        if rx[0] != CMD_PING {
            return Err(format!(
                "Unexpected ROX 10.0 ping response: 0x{:02X}",
                rx[0]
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
        let payload = &rx[3..rx.len() - 1];
        // Verified from Rox100DSHandler.decodeUnitInformation:
        // serialNumber = payload[26..38] (12 bytes), softwareRevision = payload[42..59] (17 bytes).
        let serial_number = decode_padded_latin1(&payload[26..38]);
        let firmware_version = decode_padded_latin1(&payload[42..59]);
        Ok(DeviceInfo {
            model: DeviceModel::Rox10,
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
        let total = rx[3] as usize;
        let mut summaries = Vec::with_capacity(total);
        let mut remaining = total;
        let mut first = true;

        while remaining > 0 {
            let batch = remaining.min(HEADERS_PER_BATCH);
            let cmd = if first {
                CMD_GET_TRACK_HEADER_FIRST
            } else {
                CMD_GET_TRACK_HEADER_NEXT
            };
            first = false;
            let rx_len = 3 + batch * TRACK_HEADER_SIZE + 1;
            let hdr_rx = exchange(&mut self.transport, &[cmd], rx_len, DEFAULT_TIMEOUT)?;
            let body = &hdr_rx[3..hdr_rx.len() - 1];
            for chunk in body.chunks_exact(TRACK_HEADER_SIZE) {
                summaries.push(decode_track_header(chunk)?);
            }
            remaining -= batch;
        }
        Ok(summaries)
    }

    pub fn download_route(&mut self, summary: &RouteSummary) -> Result<Route, String> {
        let download_id: u16 = summary
            .id
            .parse()
            .map_err(|_| format!("Invalid ROX 10.0 route ID '{}'", summary.id))?;
        let id_le = download_id.to_le_bytes();

        let mut raw_points = Vec::with_capacity(summary.point_count * TRACK_POINT_SIZE);
        while raw_points.len() / TRACK_POINT_SIZE < summary.point_count {
            let loaded = raw_points.len() / TRACK_POINT_SIZE;
            let batch = (summary.point_count - loaded).min(TRACK_POINTS_PER_CHUNK);
            let rx_len = 3 + TRACK_HEADER_SIZE + batch * TRACK_POINT_SIZE + 1;
            let rx = exchange(
                &mut self.transport,
                &[CMD_GET_TRACK_DATA, id_le[0], id_le[1]],
                rx_len,
                DEFAULT_TIMEOUT,
            )?;
            raw_points.extend_from_slice(&rx[3 + TRACK_HEADER_SIZE..rx.len() - 1]);
        }

        let mut points = Vec::with_capacity(raw_points.len() / TRACK_POINT_SIZE);
        for chunk in raw_points.chunks_exact(TRACK_POINT_SIZE) {
            points.push(decode_track_point(chunk)?);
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
            waypoints: Vec::new(),
        })
    }

    pub fn upload_route(&mut self, route: &Route) -> Result<String, String> {
        if route.points.is_empty() {
            return Err("Cannot upload an empty route".into());
        }
        if route.points.len() > 2000 {
            return Err(format!(
                "Route has {} points; ROX 10.0 supports at most 2000 points",
                route.points.len()
            ));
        }

        let header = encode_track_header(route);
        let mut all_point_bytes = Vec::with_capacity(route.points.len() * TRACK_POINT_SIZE);
        for pt in &route.points {
            all_point_bytes.extend_from_slice(&encode_track_point(pt));
        }

        let chunk_byte_len = TRACK_POINTS_PER_CHUNK * TRACK_POINT_SIZE;
        for (idx, chunk) in all_point_bytes.chunks(chunk_byte_len).enumerate() {
            let cmd = if idx == 0 {
                CMD_SET_TRACK_FIRST
            } else {
                CMD_SET_TRACK_NEXT
            };
            let mut payload = Vec::with_capacity(1 + TRACK_HEADER_SIZE + chunk.len());
            payload.push(cmd);
            payload.extend_from_slice(&header);
            payload.extend_from_slice(chunk);

            let _rx = exchange(&mut self.transport, &payload, RX_ACK_LEN, DEFAULT_TIMEOUT)?;
            if !self.pace_delay.is_zero() {
                thread::sleep(self.pace_delay);
            }
        }

        Ok(route.name.clone())
    }

    pub fn delete_route(&mut self, id: &str) -> Result<(), String> {
        let download_id: u16 = id
            .parse()
            .map_err(|_| format!("Invalid ROX 10.0 route ID '{}'", id))?;
        let count_le = 1u16.to_le_bytes();
        let id_le = download_id.to_le_bytes();
        let rx = exchange(
            &mut self.transport,
            &[CMD_DELETE_TRACKS, count_le[0], count_le[1], id_le[0], id_le[1]],
            RX_ACK_LEN,
            DEFAULT_TIMEOUT,
        )?;
        if rx[0] != CMD_DELETE_TRACKS {
            return Err(format!(
                "Unexpected ROX 10.0 delete response byte: 0x{:02X}",
                rx[0]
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

    struct MockRox10 {
        rx_queue: VecDeque<u8>,
        stored: Vec<(u16, [u8; TRACK_HEADER_SIZE], Vec<u8>)>,
        in_progress_hdr: Option<[u8; TRACK_HEADER_SIZE]>,
        in_progress_pts: Vec<u8>,
        expected_total_pts: usize,
        download_offset: usize,
    }

    impl MockRox10 {
        fn new() -> Self {
            Self {
                rx_queue: VecDeque::new(),
                stored: Vec::new(),
                in_progress_hdr: None,
                in_progress_pts: Vec::new(),
                expected_total_pts: 0,
                download_offset: 0,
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

    impl SerialTransport for MockRox10 {
        fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
            assert_eq!(data[0], 0x02);
            assert!(is_valid_checksum(data));
            let cmd = data[3];
            match cmd {
                CMD_PING => self.push_reply(CMD_PING, &[]),
                CMD_UNIT_INFO => {
                    let mut body = vec![0u8; 62];
                    body[26..38].copy_from_slice(b"ROX100000042");
                    body[42..53].copy_from_slice(b"F-ROX10-1.4");
                    self.push_reply(CMD_UNIT_INFO, &body);
                }
                CMD_GET_NUM_TRACKS => {
                    self.push_reply(CMD_GET_NUM_TRACKS, &[self.stored.len() as u8]);
                }
                CMD_GET_TRACK_HEADER_FIRST => {
                    let mut body = Vec::new();
                    for item in self.stored.iter().take(HEADERS_PER_BATCH) {
                        body.extend_from_slice(&item.1);
                    }
                    self.push_reply(CMD_GET_TRACK_HEADER_FIRST, &body);
                }
                CMD_GET_TRACK_DATA => {
                    let dl_id = u16::from_le_bytes([data[4], data[5]]);
                    let item = self.stored.iter().find(|t| t.0 == dl_id).unwrap().clone();
                    let chunk_sz = TRACK_POINTS_PER_CHUNK * TRACK_POINT_SIZE;
                    let start = self.download_offset;
                    let end = (start + chunk_sz).min(item.2.len());
                    self.download_offset = if end == item.2.len() { 0 } else { end };
                    let mut body = Vec::new();
                    body.extend_from_slice(&item.1);
                    body.extend_from_slice(&item.2[start..end]);
                    self.push_reply(CMD_GET_TRACK_DATA, &body);
                }
                CMD_SET_TRACK_FIRST | CMD_SET_TRACK_NEXT => {
                    let mut hdr = [0u8; TRACK_HEADER_SIZE];
                    hdr.copy_from_slice(&data[4..4 + TRACK_HEADER_SIZE]);
                    if cmd == CMD_SET_TRACK_FIRST {
                        self.expected_total_pts = u16::from_le_bytes([hdr[246], hdr[247]]) as usize;
                        self.in_progress_hdr = Some(hdr);
                        self.in_progress_pts.clear();
                    }
                    self.in_progress_pts
                        .extend_from_slice(&data[4 + TRACK_HEADER_SIZE..data.len() - 1]);
                    if self.in_progress_pts.len() >= self.expected_total_pts * TRACK_POINT_SIZE {
                        let new_id = (self.stored.len() + 1) as u16;
                        let mut final_hdr = self.in_progress_hdr.take().unwrap();
                        final_hdr[66..68].copy_from_slice(&new_id.to_le_bytes());
                        let pts = std::mem::take(&mut self.in_progress_pts);
                        self.stored.push((new_id, final_hdr, pts));
                    }
                    self.push_reply(cmd, &[]);
                }
                CMD_DELETE_TRACKS => {
                    let cnt = u16::from_le_bytes([data[4], data[5]]) as usize;
                    for i in 0..cnt {
                        let id = u16::from_le_bytes([data[6 + i * 2], data[7 + i * 2]]);
                        self.stored.retain(|t| t.0 != id);
                    }
                    self.push_reply(CMD_DELETE_TRACKS, &[]);
                }
                other => panic!("Unexpected ROX 10 cmd 0x{:02X}", other),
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
    fn rox10_upload_list_download_delete_roundtrip() {
        let mut client = Rox10Client::new(MockRox10::new(), "mock".into());
        client.pace_delay = Duration::ZERO;

        let info = client.device_info().unwrap();
        assert_eq!(info.serial_number, "ROX100000042");
        assert_eq!(info.firmware_version, "F-ROX10-1.4");

        let points: Vec<RoutePoint> = (0..200)
            .map(|i| RoutePoint {
                lat: 47.5 + i as f64 * 0.0003,
                lon: 10.2 + i as f64 * 0.0003,
                altitude_m: 800.0 + (i % 30) as f64,
                waypoint_index: 0,
            })
            .collect();
        let mut route = Route {
            id: String::new(),
            name: "ROX10 Alpine".into(),
            description: "Test".into(),
            distance_m: 0.0,
            ascent_m: 0,
            descent_m: 0,
            rating: 0,
            guid: String::new(),
            modified_ms: 1_735_000_000_000,
            points,
            waypoints: Vec::new(),
        };
        route.finalize_for_upload(2000);

        client.upload_route(&route).unwrap();
        let list = client.list_routes().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "ROX10 Alpine");

        let dl = client.download_route(&list[0]).unwrap();
        assert_eq!(dl.points.len(), 200);

        client.delete_route(&list[0].id).unwrap();
        assert!(client.list_routes().unwrap().is_empty());
    }
}
