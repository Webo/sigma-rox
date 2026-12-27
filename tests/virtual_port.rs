//! Runs the program against a simulated ROX on a virtual serial port (a pseudo-terminal), which
//! macOS and Linux have built in. Unlike the unit tests, this covers the real port and timeouts.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

// The program has no library, so the modules needed for the simulated device are included here.
#[path = "../src"]
mod program {
    pub mod model;
    pub mod protocol;
    pub mod time;
    pub mod transport;
}
use program::{model, protocol, time, transport};

use std::ffi::{c_char, c_int, CStr};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use protocol::activity_codec::tests::{sample_header, sample_lap, sample_record};
use protocol::faults::Fault::{self, *};
use protocol::faults::{answer, Faults};
use protocol::frame::{exchange, SerialTransport};
use protocol::rox_v2::tests::MockRox11;
use protocol::settings_codec::tests::{sample_profile, sample_settings};
use transport::SerialPort;

extern "C" {
    fn posix_openpt(flags: c_int) -> c_int;
    fn grantpt(fd: c_int) -> c_int;
    fn unlockpt(fd: c_int) -> c_int;
    fn ptsname(fd: c_int) -> *const c_char;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
}
const O_RDWR: c_int = 2;
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;

/// Held while opening a port, because ptsname isn't safe to call from several threads, and while
/// starting the program, which would otherwise inherit half-opened ports of other tests and keep
/// them from closing.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A simulated ROX that answers at `path` until this is dropped.
struct VirtualRox {
    path: String,
    /// Keeps the port open and in raw mode between two runs of the program.
    port: Option<SerialPort>,
    device: Option<JoinHandle<MockRox11>>,
    finish: Option<Sender<()>>,
}

impl VirtualRox {
    fn new(device: MockRox11, faults: &[(usize, Fault)]) -> Self {
        Self::start(device, faults, usize::MAX, &[])
    }

    /// `takes` is the number of requests after which the device stops reading from the port, and
    /// `leftover` is already waiting there when the program starts.
    fn start(device: MockRox11, faults: &[(usize, Fault)], takes: usize, leftover: &[u8]) -> Self {
        let (mut master, path) = open_pty();
        let port = SerialPort::open(&path).unwrap();
        master.write_all(leftover).unwrap();
        let (finish, finished) = channel();
        let faults = Faults(faults.to_vec());
        let device = thread::spawn(move || serve(master, device, faults, takes, finished));
        Self { path, port: Some(port), device: Some(device), finish: Some(finish) }
    }

    /// Run the program and return its output, or the error it printed.
    fn run(&self, model: &str, args: &[&str]) -> Result<String, String> {
        let guard = lock();
        let mut child = Command::new(env!("CARGO_BIN_EXE_sigma-rox"))
            .args(["--port", &self.path, "--model", model])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(guard);
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > Duration::from_secs(20) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("The program hangs: {:?}", args);
            }
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        match output.status.code() {
            Some(0) => Ok(String::from_utf8(output.stdout).unwrap()),
            Some(1) if stderr.contains("Error: ") => Err(stderr),
            other => panic!("Exit code {:?}: {}", other, stderr),
        }
    }

    /// Close the port and return the device, to look at what it stored.
    fn finish(mut self) -> MockRox11 {
        self.port = None;
        self.finish = None;
        self.device.take().unwrap().join().unwrap()
    }
}

fn open_pty() -> (File, String) {
    let _guard = lock();
    unsafe {
        let fd = posix_openpt(O_RDWR);
        assert!(fd >= 0, "No pseudo-terminal: {}", std::io::Error::last_os_error());
        let master = File::from_raw_fd(fd);
        assert_eq!(fcntl(master.as_raw_fd(), F_SETFD, FD_CLOEXEC), 0);
        assert_eq!(grantpt(master.as_raw_fd()), 0);
        assert_eq!(unlockpt(master.as_raw_fd()), 0);
        let path = CStr::from_ptr(ptsname(master.as_raw_fd())).to_str().unwrap().to_string();
        (master, path)
    }
}

/// Answer requests until the port is closed, or until a fault pulls the cable.
fn serve(
    mut line: File,
    mut device: MockRox11,
    faults: Faults,
    takes: usize,
    finished: Receiver<()>,
) -> MockRox11 {
    for number in 0.. {
        if number == takes {
            let _ = finished.recv();
            break;
        }
        let mut request = vec![0; 3];
        if line.read_exact(&mut request).is_err() {
            break;
        }
        let len = u16::from_be_bytes([request[1], request[2]]) as usize;
        request.resize(3 + len + 1, 0);
        if line.read_exact(&mut request[3..]).is_err() {
            break;
        }
        let arrival = faults.apply(number, answer(&mut device, &request));
        thread::sleep(arrival.delay);
        if line.write_all(&arrival.bytes).is_err() || arrival.unplugged {
            break;
        }
    }
    device
}

/// A ROX 7.0 with some activities.
fn rox7(activities: u8) -> MockRox11 {
    let mut mock = MockRox11::new();
    for id in 1..=activities {
        // They differ in their ID and start time.
        let mut header = sample_header(204);
        (header[0], header[47]) = (id, id);
        mock.logs.push(header);
    }
    mock.log_records = vec![sample_record(48, 4); 100];
    mock.laps = vec![sample_lap(10, 20), sample_lap(30, 40)];
    mock.settings = sample_settings();
    mock.profiles = vec![sample_profile(); 3];
    mock
}

/// Fresh folder below the system's temporary one.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sigma-rox-port-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn count_files(dir: &Path, extension: &str) -> usize {
    let entries = fs::read_dir(dir).unwrap().flatten();
    entries.filter(|e| e.path().extension().is_some_and(|x| x == extension)).count()
}

fn write_route(path: &Path, points: usize) {
    let points: String = (0..points)
        .map(|i| {
            let (lat, lon) = (48.0 + i as f64 * 0.001, 11.0 + (i % 7) as f64 * 0.001);
            format!("<trkpt lat=\"{lat:.4}\" lon=\"{lon:.4}\"><ele>500</ele></trkpt>\n")
        })
        .collect();
    let gpx = format!("<gpx><trk><name>Loop</name><trkseg>{points}</trkseg></trk></gpx>");
    fs::write(path, gpx).unwrap();
}

#[test]
fn info_and_leftover_bytes() {
    // As if an earlier run had been interrupted in the middle of a reply.
    let rox = VirtualRox::start(rox7(0), &[], usize::MAX, &[0x55; 700]);
    let info = rox.run("rox7", &["info"]).unwrap();
    assert!(info.contains("ROX11000001") && info.contains("F-ROX-1.08"), "{}", info);
    rox.finish();
}

#[test]
fn routes_roundtrip() {
    let dir = temp_dir("routes");
    let (sent, received) = (dir.join("sent.gpx"), dir.join("received.gpx"));
    write_route(&sent, 250);
    let rox = VirtualRox::new(MockRox11::new(), &[]);
    rox.run("rox11", &["upload", sent.to_str().unwrap()]).unwrap();
    assert!(rox.run("rox11", &["list"]).unwrap().contains("ROUTES (1)"));
    rox.run("rox11", &["download", "1", "-o", received.to_str().unwrap()]).unwrap();
    assert_eq!(fs::read_to_string(&received).unwrap().matches("<trkpt").count(), 250);
    rox.run("rox11", &["delete", "1"]).unwrap();
    assert!(rox.run("rox11", &["list"]).unwrap().contains("No routes"));
    rox.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sync_continues_after_unplugging() {
    let dir = temp_dir("sync");
    let sync = ["sync", dir.to_str().unwrap(), "--tz", "Europe/Berlin"];
    // Request 9 is in the middle of the second activity.
    let rox = VirtualRox::new(rox7(2), &[(9, Unplugged(1000))]);
    let started = Instant::now();
    rox.run("rox7", &sync).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(4), "Waited for an unplugged device");
    assert_eq!((count_files(&dir, "gpx"), count_files(&dir, "part")), (1, 0));
    rox.finish();

    let rox = VirtualRox::new(rox7(2), &[]);
    assert!(rox.run("rox7", &sync).unwrap().contains("Saved 1 new activity."));
    assert!(rox.run("rox7", &sync).unwrap().contains("No new activities."));
    assert_eq!(count_files(&dir, "gpx"), 2);
    rox.finish();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn silent_device_times_out() {
    let rox = VirtualRox::new(rox7(0), &[(0, NoReply)]);
    let started = Instant::now();
    let error = rox.run("rox7", &["info"]).unwrap_err();
    let seconds = started.elapsed().as_secs_f32();
    assert!(error.contains("Timed out"), "{}", error);
    assert!((5.0..9.0).contains(&seconds), "Took {} s", seconds);
    rox.finish();
}

#[test]
fn settings_despite_a_cut_off_and_a_slow_reply() {
    // Requests: 0 and 1 read the settings, 2 changes them, 3 reads them back.
    let faults = [(0, CutOff(20)), (2, Late(Duration::from_secs(2)))];
    let rox = VirtualRox::new(rox7(0), &faults);
    let output = rox.run("rox7", &["settings", "set", "recording-interval=5s"]).unwrap();
    assert!(output.contains("recording-interval: 10s -> 5s"), "{}", output);
    assert_ne!(rox.finish().settings, sample_settings());
}

/// A frozen device may leave the port's buffer full, which must not block the program forever.
#[test]
fn device_that_stops_reading_times_out() {
    let dir = temp_dir("frozen");
    let file = dir.join("route.gpx");
    write_route(&file, 2000);
    for takes in [0, 1] {
        let rox = VirtualRox::start(MockRox11::new(), &[], takes, &[]);
        let error = rox.run("rox11", &["upload", file.to_str().unwrap()]).unwrap_err();
        assert!(error.contains("Timed out"), "{}", error);
        rox.finish();
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// The port itself, with timeouts shorter than those of the program.
#[test]
fn port_timeouts() {
    let (mut line, path) = open_pty();
    let mut port = SerialPort::open(&path).unwrap();
    let timeout = Duration::from_millis(300);

    let started = Instant::now();
    let error = exchange(&mut port, &[17], 4, timeout).unwrap_err();
    assert!(error.contains("0 of 4 bytes"), "{}", error);
    assert!((250..2000).contains(&started.elapsed().as_millis()));
    line.read_exact(&mut [0; 5]).unwrap();

    // The timeout is for the whole reply, however often single bytes arrive.
    let slow = thread::spawn(move || {
        for _ in 0..6 {
            line.write_all(&[1]).unwrap();
            thread::sleep(Duration::from_millis(100));
        }
        line
    });
    let mut buf = [0; 6];
    let error = port.read_exact_timeout(&mut buf, timeout).unwrap_err();
    assert!(error.contains("of 6 bytes") && !error.contains("(0 of"), "{}", error);
    let mut line = slow.join().unwrap();
    port.flush_input().unwrap();

    // Bytes that arrive in pieces, but in time.
    line.write_all(&[1, 2]).unwrap();
    let rest = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        line.write_all(&[3, 4]).unwrap();
        line
    });
    let mut buf = [0; 4];
    port.read_exact_timeout(&mut buf, Duration::from_secs(5)).unwrap();
    assert_eq!(buf, [1, 2, 3, 4]);

    // Unplugged
    drop(rest.join().unwrap());
    let started = Instant::now();
    port.read_exact_timeout(&mut buf, Duration::from_secs(5)).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
}
