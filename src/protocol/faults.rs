//! Transmission faults for the tests: a simulated device behind a line that loses, delays or
//! damages its replies. Time is simulated too, so even long timeouts take no time to test.

use std::collections::VecDeque;
use std::time::Duration;

use super::frame::SerialTransport;

/// What goes wrong with the reply to a request. The device has carried out the request by then.
#[derive(Debug, Clone, Copy)]
pub enum Fault {
    NoReply,
    /// The reply stops after this many bytes.
    CutOff(usize),
    /// One bit of this byte is wrong.
    Damaged(usize),
    /// The whole reply arrives this much later.
    Late(Duration),
    /// The cable is pulled after this many bytes of the reply.
    Unplugged(usize),
}

/// What arrives of a reply.
pub struct Arrival {
    pub delay: Duration,
    pub bytes: Vec<u8>,
    pub unplugged: bool,
}

/// Faults by the number of the request they apply to, starting at 0.
#[derive(Default)]
pub struct Faults(pub Vec<(usize, Fault)>);

impl Faults {
    pub fn apply(&self, request: usize, mut reply: Vec<u8>) -> Arrival {
        let (mut delay, mut unplugged) = (Duration::ZERO, false);
        match self.0.iter().find(|(number, _)| *number == request).map(|(_, fault)| *fault) {
            None => {}
            Some(Fault::NoReply) => reply.clear(),
            Some(Fault::CutOff(len)) => reply.truncate(len),
            Some(Fault::Damaged(at)) => reply[at] ^= 1,
            Some(Fault::Late(by)) => delay = by,
            Some(Fault::Unplugged(len)) => {
                reply.truncate(len);
                unplugged = true;
            }
        }
        Arrival { delay, bytes: reply, unplugged }
    }
}

/// Pass a request to a simulated device and return its whole reply.
pub fn answer<T: SerialTransport>(device: &mut T, request: &[u8]) -> Vec<u8> {
    device.write_all(request).unwrap();
    let mut reply = Vec::new();
    let mut byte = [0];
    while device.read_exact_timeout(&mut byte, Duration::ZERO).is_ok() {
        reply.push(byte[0]);
    }
    reply
}

pub struct FaultyLine<T> {
    pub device: T,
    pub faults: Faults,
    /// The command bytes of all requests sent.
    pub sent: Vec<u8>,
    /// The simulated time since the start.
    pub now: Duration,
    /// Bytes on their way, with the time they arrive.
    incoming: VecDeque<(Duration, u8)>,
    unplugged: bool,
}

impl<T> FaultyLine<T> {
    pub fn new(device: T, faults: &[(usize, Fault)]) -> Self {
        Self {
            device,
            faults: Faults(faults.to_vec()),
            sent: Vec::new(),
            now: Duration::ZERO,
            incoming: VecDeque::new(),
            unplugged: false,
        }
    }
}

impl<T: SerialTransport> SerialTransport for FaultyLine<T> {
    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        if self.unplugged {
            return Err("Unplugged".into());
        }
        let reply = answer(&mut self.device, data);
        let arrival = self.faults.apply(self.sent.len(), reply);
        self.sent.push(data[3]);
        self.unplugged = arrival.unplugged;
        // Replies never overtake each other.
        let earliest = self.incoming.back().map_or(self.now, |(at, _)| *at);
        let at = earliest.max(self.now + arrival.delay);
        self.incoming.extend(arrival.bytes.into_iter().map(|b| (at, b)));
        Ok(())
    }

    fn read_exact_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<(), String> {
        let deadline = self.now + timeout;
        for b in buf.iter_mut() {
            match self.incoming.front().copied() {
                Some((at, byte)) if at <= deadline => {
                    self.incoming.pop_front();
                    self.now = self.now.max(at);
                    *b = byte;
                }
                None if self.unplugged => return Err("Unplugged".into()),
                _ => {
                    self.now = deadline;
                    return Err("Timed out".into());
                }
            }
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<(), String> {
        let now = self.now;
        self.incoming.retain(|(at, _)| *at > now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Fault::*;
    use super::*;
    use crate::model::{DeviceModel, Route, RoutePoint};
    use crate::protocol::activity_codec::tests::{sample_header, sample_lap, sample_record};
    use crate::protocol::rox10::tests::MockRox10;
    use crate::protocol::rox10::Rox10Client;
    use crate::protocol::rox_v2::tests::MockRox11;
    use crate::protocol::rox_v2::RoxV2Client;
    use crate::protocol::settings_codec::{PROFILE_SIZE, SETTINGS_SIZE};

    const TIMEOUT: Duration = Duration::from_secs(5);
    /// How long the program waits for the line to be quiet before it repeats a request.
    const QUIET: Duration = Duration::from_millis(300);

    /// A ROX 7.0 with one activity of 100 records and two laps.
    fn rox7(faults: &[(usize, Fault)]) -> RoxV2Client<FaultyLine<MockRox11>> {
        let mut mock = MockRox11::new();
        mock.logs = vec![sample_header(204)];
        mock.log_records = vec![sample_record(48, 4); 100];
        mock.laps = vec![sample_lap(10, 20), sample_lap(30, 40)];
        RoxV2Client::new(FaultyLine::new(mock, faults), DeviceModel::Rox7, "mock".into())
            .with_pace_delay(Duration::ZERO)
    }

    fn rox10(faults: &[(usize, Fault)]) -> Rox10Client<FaultyLine<MockRox10>> {
        Rox10Client::new(FaultyLine::new(MockRox10::new(), faults), "mock".into())
            .with_pace_delay(Duration::ZERO)
    }

    /// A route that takes two packets to send.
    fn route() -> Route {
        let point = |i| RoutePoint {
            lat: 48.0 + i as f64 * 0.001,
            lon: 11.0 + (i % 7) as f64 * 0.001,
            altitude_m: 500.0,
            waypoint_index: 0,
        };
        let mut route = Route {
            id: String::new(),
            name: "Loop".into(),
            description: String::new(),
            distance_m: 0.0,
            ascent_m: 0,
            descent_m: 0,
            rating: 0,
            guid: String::new(),
            modified_ms: 1_735_000_000_000,
            points: (0..200).map(point).collect(),
            waypoints: Vec::new(),
        };
        route.finalize_for_upload(2000);
        route
    }

    #[test]
    fn reading_is_repeated_once() {
        for fault in [NoReply, CutOff(1), CutOff(5), Damaged(3)] {
            let mut client = rox7(&[(0, fault)]);
            assert_eq!(client.activity_count(), Ok(1), "{:?}", fault);
            assert_eq!(client.transport.sent.len(), 2, "{:?}", fault);

            let mut client = rox7(&[(0, fault), (1, fault)]);
            assert!(client.activity_count().is_err(), "{:?}", fault);
            assert_eq!(client.transport.sent.len(), 2, "{:?}", fault);
        }
    }

    #[test]
    fn gives_up_after_two_timeouts() {
        let mut client = rox7(&[(0, NoReply), (1, NoReply)]);
        assert_eq!(client.activity_count(), Err("Timed out".into()));
        assert_eq!(client.transport.now, TIMEOUT + QUIET + TIMEOUT);
    }

    #[test]
    fn slow_replies_are_waited_for() {
        let mut client = rox7(&[(0, Late(TIMEOUT))]);
        assert_eq!(client.activity_count(), Ok(1));
        assert_eq!(client.transport.sent.len(), 1);
    }

    /// A reply that arrives after the timeout must not be taken for the one to a later request.
    #[test]
    fn late_replies_are_not_mixed_up() {
        for late_ms in [5100, 5299, 5400, 9000] {
            let mut client = rox7(&[(0, Late(Duration::from_millis(late_ms)))]);
            client.transport.device.profiles =
                (1..=3).map(|n| vec![n; PROFILE_SIZE]).collect::<Vec<_>>();
            for n in 1..=3 {
                assert_eq!(client.read_profile(n), Ok(vec![n; PROFILE_SIZE]), "{} ms", late_ms);
            }
        }
    }

    #[test]
    fn activity_download_starts_over() {
        let expected = rox7(&[]).download_activity(1).unwrap().to_bytes();
        // Requests: 0 is the header, 1 to 3 are the records, 4 are the laps.
        for request in 0..=4 {
            for fault in [NoReply, CutOff(100), Damaged(20)] {
                let mut client = rox7(&[(request, fault)]);
                let raw = client.download_activity(1).unwrap();
                assert!(raw.to_bytes() == expected, "{:?} at request {}", fault, request);
            }
        }
        // A reply that is later than the timeout can get in the way of the second attempt. That
        // may fail the download, but must not damage it.
        for request in 0..=4 {
            let mut client = rox7(&[(request, Late(Duration::from_secs(6)))]);
            if let Ok(raw) = client.download_activity(1) {
                assert!(raw.to_bytes() == expected, "request {}", request);
            }
        }
        // Records that fail again end the download, instead of going on forever.
        let mut client = rox7(&[(2, NoReply), (4, NoReply)]);
        assert!(client.download_activity(1).is_err());
        assert_eq!(client.transport.sent.len(), 5);
    }

    #[test]
    fn unplugging_ends_a_download_at_once() {
        for request in 0..=4 {
            for received in [0, 7] {
                let mut client = rox7(&[(request, Unplugged(received))]);
                assert!(client.download_activity(1).is_err());
                assert_eq!(client.transport.sent.len(), request + 1);
                assert_eq!(client.transport.now, Duration::ZERO);
            }
        }
    }

    /// Without a valid confirmation the change counts as failed, but it is never sent again.
    #[test]
    fn changes_are_sent_only_once() {
        for fault in [NoReply, CutOff(3), Damaged(3), Unplugged(0), Unplugged(3)] {
            let mut client = rox7(&[(0, fault)]);
            assert!(client.write_settings(&[7; SETTINGS_SIZE]).is_err(), "{:?}", fault);
            assert_eq!(client.transport.sent.len(), 1, "{:?}", fault);

            let mut client = rox7(&[(0, fault)]);
            assert!(client.write_profile(1, &[7; PROFILE_SIZE]).is_err(), "{:?}", fault);
            assert_eq!(client.transport.sent.len(), 1, "{:?}", fault);

            let mut client = rox7(&[(0, fault)]);
            assert!(client.delete_all_activities().is_err(), "{:?}", fault);
            assert_eq!(client.transport.sent.len(), 1, "{:?}", fault);

            for request in 0..2 {
                let mut client = rox7(&[(request, fault)]);
                assert!(client.upload_route(&route()).is_err(), "{:?}", fault);
                assert_eq!(client.transport.sent.len(), request + 1, "{:?}", fault);
            }
        }
    }

    /// Reading the change back is safe to repeat.
    #[test]
    fn checking_a_change_is_repeated() {
        let mut client = rox7(&[(1, CutOff(10))]);
        assert_eq!(client.write_settings(&[7; SETTINGS_SIZE]), Ok(()));
        assert_eq!(client.transport.sent.len(), 3);
        let mut client = rox7(&[(1, Unplugged(10))]);
        assert!(client.write_settings(&[7; SETTINGS_SIZE]).is_err());
    }

    /// Clearing the memory takes the device much longer than anything else.
    #[test]
    fn deleting_activities_may_take_a_minute() {
        let mut client = rox7(&[(0, Late(Duration::from_secs(59)))]);
        assert_eq!(client.delete_all_activities(), Ok(()));
        let mut client = rox7(&[(0, NoReply)]);
        assert!(client.delete_all_activities().is_err());
        assert_eq!(client.transport.now, Duration::from_secs(60));
    }

    #[test]
    fn faults_in_route_downloads_are_noticed() {
        for fault in [NoReply, CutOff(100), Damaged(300), Unplugged(100)] {
            for packet in 0..2 {
                let mut client = rox7(&[]);
                client.upload_route(&route()).unwrap();
                let summary = client.list_routes().unwrap().remove(0);
                let next = client.transport.sent.len();
                client.transport.faults = Faults(vec![(next + packet, fault)]);
                assert!(client.download_route(&summary).is_err(), "{:?}", fault);

                let mut client = rox10(&[]);
                client.upload_route(&route()).unwrap();
                let summary = client.list_routes().unwrap().remove(0);
                let next = client.transport.sent.len();
                client.transport.faults = Faults(vec![(next + packet, fault)]);
                assert!(client.download_route(&summary).is_err(), "{:?}", fault);
            }
        }
    }

    #[test]
    fn rox10_faults_are_noticed() {
        for fault in [NoReply, CutOff(3), Damaged(2), Unplugged(3)] {
            for request in 0..2 {
                let faults = [(request, fault)];
                assert!(rox10(&faults).device_info().is_err(), "{:?}", fault);
                let mut client = rox10(&faults);
                assert!(client.upload_route(&route()).is_err(), "{:?}", fault);
                assert_eq!(client.transport.sent.len(), request + 1, "{:?}", fault);
            }
            assert!(rox10(&[(0, fault)]).list_routes().is_err(), "{:?}", fault);
            assert!(rox10(&[(0, fault)]).delete_route("1").is_err(), "{:?}", fault);
        }
        assert!(rox10(&[(0, Late(TIMEOUT))]).device_info().is_ok());
    }
}
