//! USB serial ports (19200 8N1, no flow control) and finding the ones that belong to a device.

#[cfg(unix)]
mod posix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use posix::{discover_serial_devices, SerialPort};
#[cfg(windows)]
pub use windows::{discover_serial_devices, SerialPort};

use crate::model::DeviceModel;

#[derive(Debug, Clone)]
pub struct DiscoveredSerialDevice {
    pub model: DeviceModel,
    pub port_path: String,
    pub vid: u16,
    pub pid: u16,
}
