//! Windows serial port (Win32 communications API) and USB-Serial VID/PID discovery (SetupAPI).
//!
//! Windows 10 and later load their own driver (`usbser.sys`) for USB CDC-ACM devices, which gives
//! them a COM port.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr;
use std::time::{Duration, Instant};

use super::DiscoveredSerialDevice;
use crate::model::DeviceModel;
use crate::protocol::frame::{drain, SerialTransport};

type Handle = *mut c_void;
type Bool = i32;

// ============================================================================
// Serial port
// ============================================================================

/// `DCB`, with its bit field as `flags`.
#[repr(C)]
#[derive(Default)]
struct Dcb {
    length: u32,
    baud_rate: u32,
    flags: u32,
    reserved: u16,
    xon_lim: u16,
    xoff_lim: u16,
    byte_size: u8,
    parity: u8,
    stop_bits: u8,
    xon_char: u8,
    xoff_char: u8,
    error_char: u8,
    eof_char: u8,
    evt_char: u8,
    reserved1: u16,
}
const _: () = assert!(size_of::<Dcb>() == 28);

const DCB_BINARY: u32 = 1;
const DCB_DTR_CONTROL_ENABLE: u32 = 1 << 4;
const DCB_RTS_CONTROL_ENABLE: u32 = 1 << 12;
const NO_PARITY: u8 = 0;
const ONE_STOP_BIT: u8 = 0;

/// `COMMTIMEOUTS`, all in milliseconds.
#[repr(C)]
struct CommTimeouts {
    read_interval: u32,
    read_total_multiplier: u32,
    read_total_constant: u32,
    write_total_multiplier: u32,
    write_total_constant: u32,
}

const WRITE_TIMEOUT_MS: u32 = 5000;
const PURGE_RXCLEAR: u32 = 0x0008;

#[link(name = "kernel32")]
extern "system" {
    fn GetCommState(file: Handle, dcb: *mut Dcb) -> Bool;
    fn SetCommState(file: Handle, dcb: *const Dcb) -> Bool;
    fn SetCommTimeouts(file: Handle, timeouts: *const CommTimeouts) -> Bool;
    fn PurgeComm(file: Handle, flags: u32) -> Bool;
    fn ReadFile(
        file: Handle,
        buffer: *mut c_void,
        size: u32,
        read: *mut u32,
        overlapped: *mut c_void,
    ) -> Bool;
    fn WriteFile(
        file: Handle,
        buffer: *const c_void,
        size: u32,
        written: *mut u32,
        overlapped: *mut c_void,
    ) -> Bool;
}

pub struct SerialPort {
    file: File,
}

impl SerialPort {
    /// Open a COM port such as `COM3` in raw mode: 19200 baud, 8N1, no flow control.
    pub fn open(path: &str) -> Result<Self, String> {
        // Serial ports can't be shared, so CreateFile requires a share mode of 0.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(device_path(path))
            .map_err(|e| match e.kind() {
                io::ErrorKind::PermissionDenied => format!(
                    "Failed to open serial port '{}': {}. Is another program using it, such as \
                     SIGMA Data Center?",
                    path, e
                ),
                _ => format!("Failed to open serial port '{}': {}", path, e),
            })?;
        let mut port = Self { file };

        let mut dcb = Dcb { length: size_of::<Dcb>() as u32, ..Default::default() };
        if unsafe { GetCommState(port.handle(), &mut dcb) } == 0 {
            return Err(last_error(&format!("GetCommState failed on '{}'", path)));
        }
        dcb.baud_rate = 19200;
        // Replaces all flags, which turns off flow control and any changes to the data. DTR and
        // RTS are on, as macOS and Linux set them when they open a port.
        dcb.flags = DCB_BINARY | DCB_DTR_CONTROL_ENABLE | DCB_RTS_CONTROL_ENABLE;
        dcb.byte_size = 8;
        dcb.parity = NO_PARITY;
        dcb.stop_bits = ONE_STOP_BIT;
        if unsafe { SetCommState(port.handle(), &dcb) } == 0 {
            return Err(last_error(&format!("SetCommState failed on '{}'", path)));
        }

        // An earlier run may have been interrupted in the middle of a response.
        drain(&mut port);
        Ok(port)
    }

    fn handle(&self) -> Handle {
        self.file.as_raw_handle()
    }

    /// Let reads end once the buffer is full or `read_ms` have passed.
    fn set_timeouts(&self, read_ms: u32) -> Result<(), String> {
        let timeouts = CommTimeouts {
            read_interval: 0,
            read_total_multiplier: 0,
            read_total_constant: read_ms,
            write_total_multiplier: 0,
            write_total_constant: WRITE_TIMEOUT_MS,
        };
        if unsafe { SetCommTimeouts(self.handle(), &timeouts) } == 0 {
            return Err(last_error("SetCommTimeouts failed"));
        }
        Ok(())
    }
}

impl SerialTransport for SerialPort {
    fn write_all(&mut self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            let mut n = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.handle(),
                    data.as_ptr().cast(),
                    data.len() as u32,
                    &mut n,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(last_error("Serial write failed"));
            }
            if n == 0 {
                return Err("Timed out writing to the device".into());
            }
            data = &data[n as usize..];
        }
        Ok(())
    }

    fn read_exact_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut received = 0usize;

        while received < buf.len() {
            let left_ms = deadline.saturating_duration_since(Instant::now()).as_millis();
            if left_ms == 0 {
                return Err(format!(
                    "Timed out reading from device ({} of {} bytes received)",
                    received,
                    buf.len()
                ));
            }
            // Never 0 here, which would wait forever.
            self.set_timeouts(left_ms.min(i32::MAX as u128) as u32)?;

            let rest = &mut buf[received..];
            let mut n = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.handle(),
                    rest.as_mut_ptr().cast(),
                    rest.len() as u32,
                    &mut n,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(last_error("Serial read failed"));
            }
            received += n as usize;
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<(), String> {
        unsafe { PurgeComm(self.handle(), PURGE_RXCLEAR) };
        Ok(())
    }
}

fn last_error(what: &str) -> String {
    format!("{}: {}", what, io::Error::last_os_error())
}

/// `COM10` and above can only be opened with the `\\.\` prefix, which works for all ports.
fn device_path(port: &str) -> String {
    if port.starts_with(r"\\") {
        port.to_string()
    } else {
        format!(r"\\.\{}", port)
    }
}

// ============================================================================
// Discovery
// ============================================================================

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// Device class "Ports (COM & LPT)".
const GUID_DEVCLASS_PORTS: Guid =
    Guid(0x4D36_E978, 0xE325, 0x11CE, [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18]);

/// `SP_DEVINFO_DATA`
#[repr(C)]
struct DevInfoData {
    size: u32,
    class_guid: Guid,
    dev_inst: u32,
    reserved: usize,
}

const INVALID_HANDLE: Handle = -1isize as Handle;
const DIGCF_PRESENT: u32 = 0x02;
const DICS_FLAG_GLOBAL: u32 = 1;
const DIREG_DEV: u32 = 1;
const KEY_QUERY_VALUE: u32 = 1;
const RRF_RT_REG_SZ: u32 = 2;

#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class: *const Guid,
        enumerator: *const u16,
        parent: Handle,
        flags: u32,
    ) -> Handle;
    fn SetupDiEnumDeviceInfo(set: Handle, index: u32, data: *mut DevInfoData) -> Bool;
    fn SetupDiGetDeviceInstanceIdW(
        set: Handle,
        data: *const DevInfoData,
        id: *mut u16,
        id_len: u32,
        required_len: *mut u32,
    ) -> Bool;
    fn SetupDiOpenDevRegKey(
        set: Handle,
        data: *const DevInfoData,
        scope: u32,
        hw_profile: u32,
        key_type: u32,
        access: u32,
    ) -> Handle;
    fn SetupDiDestroyDeviceInfoList(set: Handle) -> Bool;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: Handle,
        sub_key: *const u16,
        value: *const u16,
        flags: u32,
        value_type: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
}

pub fn discover_serial_devices() -> Vec<DiscoveredSerialDevice> {
    let mut found = Vec::new();
    unsafe {
        let set =
            SetupDiGetClassDevsW(&GUID_DEVCLASS_PORTS, ptr::null(), ptr::null_mut(), DIGCF_PRESENT);
        if set == INVALID_HANDLE {
            return found;
        }
        for index in 0.. {
            let mut data = DevInfoData {
                size: size_of::<DevInfoData>() as u32,
                class_guid: Guid(0, 0, 0, [0; 8]),
                dev_inst: 0,
                reserved: 0,
            };
            if SetupDiEnumDeviceInfo(set, index, &mut data) == 0 {
                break;
            }
            let Some((vid, pid)) = instance_id(set, &data).as_deref().and_then(parse_usb_id) else {
                continue;
            };
            let Some(model) = DeviceModel::from_vid_pid(vid, pid) else { continue };
            if let Some(port_path) = port_name(set, &data) {
                found.push(DiscoveredSerialDevice { model, port_path, vid, pid });
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    found
}

unsafe fn instance_id(set: Handle, data: &DevInfoData) -> Option<String> {
    let mut id = [0u16; 512];
    let ok =
        SetupDiGetDeviceInstanceIdW(set, data, id.as_mut_ptr(), id.len() as u32, ptr::null_mut());
    (ok != 0).then(|| from_wide(&id))
}

/// The name of the port, such as `COM3`, which Windows keeps in the registry key of the device.
unsafe fn port_name(set: Handle, data: &DevInfoData) -> Option<String> {
    let key = SetupDiOpenDevRegKey(set, data, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_QUERY_VALUE);
    if key == INVALID_HANDLE {
        return None;
    }
    let value: Vec<u16> = "PortName\0".encode_utf16().collect();
    let mut name = [0u16; 64];
    let mut size = size_of_val(&name) as u32;
    let status = RegGetValueW(
        key,
        ptr::null(),
        value.as_ptr(),
        RRF_RT_REG_SZ,
        ptr::null_mut(),
        name.as_mut_ptr().cast(),
        &mut size,
    );
    RegCloseKey(key);
    let name = from_wide(&name);
    (status == 0 && !name.is_empty()).then_some(name)
}

fn from_wide(text: &[u16]) -> String {
    let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..len])
}

/// Vendor and product ID from a device instance ID such as `USB\VID_1D9D&PID_1050\5&1A2B3C&0&2`.
fn parse_usb_id(id: &str) -> Option<(u16, u16)> {
    let id = id.to_ascii_uppercase();
    let hex_after = |key: &str| {
        let start = id.find(key)? + key.len();
        u16::from_str_radix(id.get(start..start + 4)?, 16).ok()
    };
    Some((hex_after("VID_")?, hex_after("PID_")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_ids() {
        let id = r"USB\VID_1D9D&PID_1050\5&1A2B3C&0&2";
        assert_eq!(parse_usb_id(id), Some((0x1D9D, 0x1050)));
        let id = r"usb\vid_0483&pid_5740&mi_00\6&0&0000";
        assert_eq!(parse_usb_id(id), Some((0x0483, 0x5740)));
        assert_eq!(parse_usb_id(r"ACPI\PNP0501\0"), None);
        assert_eq!(parse_usb_id(r"USB\VID_1D9D&PID_10"), None);
    }

    #[test]
    fn port_paths() {
        assert_eq!(device_path("COM12"), r"\\.\COM12");
        assert_eq!(device_path(r"\\.\COM12"), r"\\.\COM12");
    }

    #[test]
    fn missing_port_and_discovery() {
        assert!(SerialPort::open("COM250").is_err());
        discover_serial_devices();
    }
}
