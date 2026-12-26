//! POSIX raw serial port (19200 8N1, no flow control) and OS-native USB-Serial VID/PID discovery
//! for macOS (IOKit `IOSerialBSDClient` -> parent `IOUSBDevice`) and Linux (`/sys/class/tty`).

use std::ffi::{CStr, CString};
use std::io;
use std::os::raw::{c_char, c_int, c_short, c_uchar, c_ulong, c_void};
use std::time::{Duration, Instant};

use crate::model::DeviceModel;
use crate::protocol::frame::{drain, SerialTransport};

#[derive(Debug, Clone)]
pub struct DiscoveredSerialDevice {
    pub model: DeviceModel,
    pub port_path: String,
    pub vid: u16,
    pub pid: u16,
}

// ============================================================================
// POSIX Serial Port (macOS & Linux)
// ============================================================================

#[cfg(target_os = "macos")]
mod sys {
    use super::*;
    pub type TcFlag = c_ulong;
    pub type Speed = c_ulong;
    pub const NCCS: usize = 20;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: TcFlag,
        pub c_oflag: TcFlag,
        pub c_cflag: TcFlag,
        pub c_lflag: TcFlag,
        pub c_cc: [c_uchar; NCCS],
        pub c_ispeed: Speed,
        pub c_ospeed: Speed,
    }

    pub const O_RDWR: c_int = 0x0002;
    pub const O_NOCTTY: c_int = 0x20000;
    pub const O_NONBLOCK: c_int = 0x0004;
    pub const F_GETFL: c_int = 3;
    pub const F_SETFL: c_int = 4;

    pub const CSIZE: TcFlag = 0x0300;
    pub const CS8: TcFlag = 0x0300;
    pub const CSTOPB: TcFlag = 0x0400;
    pub const PARENB: TcFlag = 0x1000;
    pub const CRTSCTS: TcFlag = 0x30000;
    pub const CLOCAL: TcFlag = 0x8000;
    pub const CREAD: TcFlag = 0x0800;

    pub const TCSANOW: c_int = 0;
    pub const TCIFLUSH: c_int = 1;
    pub const VMIN: usize = 16;
    pub const VTIME: usize = 17;
    pub const B19200: Speed = 19200;
    pub const POLLIN: c_short = 1;
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    pub type TcFlag = u32;
    pub type Speed = u32;
    pub const NCCS: usize = 32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: TcFlag,
        pub c_oflag: TcFlag,
        pub c_cflag: TcFlag,
        pub c_lflag: TcFlag,
        pub c_line: c_uchar,
        pub c_cc: [c_uchar; NCCS],
        pub c_ispeed: Speed,
        pub c_ospeed: Speed,
    }

    pub const O_RDWR: c_int = 0x0002;
    pub const O_NOCTTY: c_int = 0x0100;
    pub const O_NONBLOCK: c_int = 0x0800;
    pub const F_GETFL: c_int = 3;
    pub const F_SETFL: c_int = 4;

    pub const CSIZE: TcFlag = 0o000060;
    pub const CS8: TcFlag = 0o000060;
    pub const CSTOPB: TcFlag = 0o000100;
    pub const PARENB: TcFlag = 0o000400;
    pub const CRTSCTS: TcFlag = 0o20000000000;
    pub const CLOCAL: TcFlag = 0o004000;
    pub const CREAD: TcFlag = 0o000200;

    pub const TCSANOW: c_int = 0;
    pub const TCIFLUSH: c_int = 0;
    pub const VMIN: usize = 6;
    pub const VTIME: usize = 5;
    pub const B19200: Speed = 0o000016;
    pub const POLLIN: c_short = 1;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

extern "C" {
    fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn tcgetattr(fd: c_int, termios_p: *mut sys::Termios) -> c_int;
    fn tcsetattr(fd: c_int, optional_actions: c_int, termios_p: *const sys::Termios) -> c_int;
    fn tcflush(fd: c_int, queue_selector: c_int) -> c_int;
    fn cfmakeraw(termios_p: *mut sys::Termios);
    fn cfsetspeed(termios_p: *mut sys::Termios, speed: sys::Speed) -> c_int;
}

pub struct PosixSerialPort {
    fd: c_int,
}

impl PosixSerialPort {
    /// Open a USB serial device and configure it identically to SIGMA Data Center's
    /// `macUsbLib` (`ORSSerialPort`): raw mode, 19200 baud, 8N1, no flow control.
    pub fn open(path: &str) -> Result<Self, String> {
        let c_path = CString::new(path).map_err(|_| format!("Invalid serial path '{}'", path))?;
        let fd = unsafe { open(c_path.as_ptr(), sys::O_RDWR | sys::O_NOCTTY | sys::O_NONBLOCK) };
        if fd < 0 {
            return Err(format!(
                "Failed to open serial port '{}': {}",
                path,
                io::Error::last_os_error()
            ));
        }

        // Clear O_NONBLOCK after opening (matching ORSSerialPort::open).
        let flags = unsafe { fcntl(fd, sys::F_GETFL) };
        if flags >= 0 {
            unsafe {
                fcntl(fd, sys::F_SETFL, flags & !sys::O_NONBLOCK);
            }
        }

        let mut tio: sys::Termios = unsafe { std::mem::zeroed() };
        if unsafe { tcgetattr(fd, &mut tio) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(format!("tcgetattr failed on '{}': {}", path, err));
        }

        unsafe { cfmakeraw(&mut tio) };
        tio.c_cflag &= !(sys::CSIZE | sys::PARENB | sys::CSTOPB | sys::CRTSCTS);
        tio.c_cflag |= sys::CS8 | sys::CREAD | sys::CLOCAL;
        tio.c_cc[sys::VMIN] = 1;
        tio.c_cc[sys::VTIME] = 0;

        if unsafe { cfsetspeed(&mut tio, sys::B19200) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(format!("cfsetspeed(19200) failed on '{}': {}", path, err));
        }

        if unsafe { tcsetattr(fd, sys::TCSANOW, &tio) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd) };
            return Err(format!("tcsetattr failed on '{}': {}", path, err));
        }

        // An earlier run may have been interrupted in the middle of a response.
        let mut port = Self { fd };
        drain(&mut port);
        Ok(port)
    }
}

impl Drop for PosixSerialPort {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { close(self.fd) };
        }
    }
}

impl SerialTransport for PosixSerialPort {
    fn write_all(&mut self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            let n = unsafe { write(self.fd, data.as_ptr() as *const c_void, data.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("Serial write failed: {}", err));
            }
            if n == 0 {
                return Err("Serial write returned 0 bytes".into());
            }
            data = &data[n as usize..];
        }
        Ok(())
    }

    fn read_exact_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut received = 0usize;

        while received < buf.len() {
            let now = Instant::now();
            if now >= deadline {
                return Err(format!(
                    "Timed out reading from device ({} of {} bytes received)",
                    received,
                    buf.len()
                ));
            }
            let rem_ms = deadline
                .duration_since(now)
                .as_millis()
                .min(i32::MAX as u128) as c_int;

            let mut pfd = PollFd {
                fd: self.fd,
                events: sys::POLLIN,
                revents: 0,
            };
            let pr = unsafe { poll(&mut pfd, 1, rem_ms) };
            if pr < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(format!("Serial poll failed: {}", err));
            }
            if pr == 0 {
                return Err(format!(
                    "Timed out reading from device ({} of {} bytes received)",
                    received,
                    buf.len()
                ));
            }

            let n = unsafe {
                read(
                    self.fd,
                    buf[received..].as_mut_ptr() as *mut c_void,
                    buf.len() - received,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted || err.kind() == io::ErrorKind::WouldBlock
                {
                    continue;
                }
                return Err(format!("Serial read failed: {}", err));
            }
            if n == 0 {
                return Err(format!(
                    "Serial port closed unexpectedly ({} of {} bytes received)",
                    received,
                    buf.len()
                ));
            }
            received += n as usize;
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<(), String> {
        unsafe { tcflush(self.fd, sys::TCIFLUSH) };
        Ok(())
    }
}

// ============================================================================
// macOS IOKit USB-Serial Discovery (mirrors macUsbLib.framework)
// ============================================================================

#[cfg(target_os = "macos")]
pub fn discover_serial_devices() -> Vec<DiscoveredSerialDevice> {
    use std::ptr;

    type MachPort = u32;
    type IoObject = u32;
    type IoIterator = u32;
    type IoRegistryEntry = u32;
    type KernReturn = i32;
    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFMutableDictionaryRef = *mut c_void;
    type CFNumberRef = *const c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_IO_REGISTRY_ITERATE_PARENTS: u32 = 0x0000_0002;
    const K_IO_REGISTRY_ITERATE_RECURSIVELY: u32 = 0x0000_0001;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOServiceMatching(name: *const c_char) -> CFMutableDictionaryRef;
        fn IOServiceGetMatchingServices(
            main_port: MachPort,
            matching: CFMutableDictionaryRef,
            existing: *mut IoIterator,
        ) -> KernReturn;
        fn IOIteratorNext(iterator: IoIterator) -> IoObject;
        fn IOObjectRelease(object: IoObject) -> KernReturn;
        fn IORegistryEntryCreateCFProperty(
            entry: IoRegistryEntry,
            key: CFStringRef,
            allocator: CFAllocatorRef,
            options: u32,
        ) -> CFTypeRef;
        fn IORegistryEntrySearchCFProperty(
            entry: IoRegistryEntry,
            plane: *const c_char,
            key: CFStringRef,
            allocator: CFAllocatorRef,
            options: u32,
        ) -> CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFNumberGetValue(
            number: CFNumberRef,
            the_type: isize,
            value_ptr: *mut c_void,
        ) -> bool;
        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
    }

    unsafe fn cf_str(s: &[u8]) -> CFStringRef {
        CFStringCreateWithCString(ptr::null(), s.as_ptr() as *const c_char, K_CF_STRING_ENCODING_UTF8)
    }

    unsafe fn get_parent_u16(entry: IoRegistryEntry, key_cstr: &[u8]) -> Option<u16> {
        let key = cf_str(key_cstr);
        if key.is_null() {
            return None;
        }
        let plane = b"IOService\0".as_ptr() as *const c_char;
        let prop = IORegistryEntrySearchCFProperty(
            entry,
            plane,
            key,
            ptr::null(),
            K_IO_REGISTRY_ITERATE_PARENTS | K_IO_REGISTRY_ITERATE_RECURSIVELY,
        );
        CFRelease(key);
        if prop.is_null() {
            return None;
        }
        let mut out: Option<u16> = None;
        if CFGetTypeID(prop) == CFNumberGetTypeID() {
            let mut val: i32 = 0;
            if CFNumberGetValue(prop, K_CF_NUMBER_SINT32_TYPE, &mut val as *mut i32 as *mut c_void) {
                out = Some(val as u16);
            }
        }
        CFRelease(prop);
        out
    }

    unsafe fn get_entry_string(entry: IoRegistryEntry, key_cstr: &[u8]) -> Option<String> {
        let key = cf_str(key_cstr);
        if key.is_null() {
            return None;
        }
        let prop = IORegistryEntryCreateCFProperty(entry, key, ptr::null(), 0);
        CFRelease(key);
        if prop.is_null() {
            return None;
        }
        let mut out = None;
        if CFGetTypeID(prop) == CFStringGetTypeID() {
            let mut buf = [0i8; 512];
            if CFStringGetCString(
                prop,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            ) {
                if let Ok(s) = CStr::from_ptr(buf.as_ptr()).to_str() {
                    out = Some(s.to_string());
                }
            }
        }
        CFRelease(prop);
        out
    }

    let mut found = Vec::new();
    unsafe {
        let matching = IOServiceMatching(b"IOSerialBSDClient\0".as_ptr() as *const c_char);
        if matching.is_null() {
            return found;
        }
        let mut iter: IoIterator = 0;
        if IOServiceGetMatchingServices(0, matching, &mut iter) != 0 {
            return found;
        }
        loop {
            let service = IOIteratorNext(iter);
            if service == 0 {
                break;
            }
            if let (Some(vid), Some(pid), Some(path)) = (
                get_parent_u16(service, b"idVendor\0"),
                get_parent_u16(service, b"idProduct\0"),
                get_entry_string(service, b"IOCalloutDevice\0"),
            ) {
                if let Some(model) = DeviceModel::from_vid_pid(vid, pid) {
                    found.push(DiscoveredSerialDevice {
                        model,
                        port_path: path,
                        vid,
                        pid,
                    });
                }
            }
            IOObjectRelease(service);
        }
        IOObjectRelease(iter);
    }
    found
}

// ============================================================================
// Linux sysfs USB-Serial Discovery
// ============================================================================

#[cfg(target_os = "linux")]
pub fn discover_serial_devices() -> Vec<DiscoveredSerialDevice> {
    use std::fs;
    use std::path::Path;

    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/tty") else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("ttyACM") && !name.starts_with("ttyUSB") {
            continue;
        }
        let dev_link = entry.path().join("device");
        let Ok(mut cur) = fs::canonicalize(&dev_link) else {
            continue;
        };
        for _ in 0..5 {
            let vid_path = cur.join("idVendor");
            let pid_path = cur.join("idProduct");
            if vid_path.is_file() && pid_path.is_file() {
                if let (Ok(vs), Ok(ps)) = (fs::read_to_string(&vid_path), fs::read_to_string(&pid_path)) {
                    if let (Ok(vid), Ok(pid)) = (
                        u16::from_str_radix(vs.trim(), 16),
                        u16::from_str_radix(ps.trim(), 16),
                    ) {
                        if let Some(model) = DeviceModel::from_vid_pid(vid, pid) {
                            let port_path = format!("/dev/{}", name);
                            if Path::new(&port_path).exists() {
                                found.push(DiscoveredSerialDevice {
                                    model,
                                    port_path,
                                    vid,
                                    pid,
                                });
                            }
                        }
                    }
                }
                break;
            }
            if !cur.pop() {
                break;
            }
        }
    }
    found
}
