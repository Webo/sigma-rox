pub mod mass_storage;

use std::path::PathBuf;

use crate::device::mass_storage::{discover_mass_storage_devices, MassStorageDevice};
use crate::model::{ActivitySummary, DeviceInfo, DeviceModel, Route, RouteSummary};
use crate::protocol::rox10::Rox10Client;
use crate::protocol::rox_v2::RoxV2Client;
use crate::transport::{discover_serial_devices, SerialPort};

/// Examples for the help and error texts.
#[cfg(target_os = "macos")]
mod example {
    pub const PORT: &str = "/dev/cu.usbmodem14101";
    pub const MOUNT: &str = "/Volumes/ROX_111";
}
#[cfg(all(unix, not(target_os = "macos")))]
mod example {
    pub const PORT: &str = "/dev/ttyACM0";
    pub const MOUNT: &str = "/media/ROX_111";
}
#[cfg(windows)]
mod example {
    pub const PORT: &str = "COM3";
    pub const MOUNT: &str = r"E:\";
}
pub use example::{MOUNT as EXAMPLE_MOUNT, PORT as EXAMPLE_PORT};

#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    pub model: DeviceModel,
    pub transport_kind: &'static str,
    pub path: String,
    pub details: String,
}

/// Unified connected Sigma GPS device handle (USB-Serial or USB Mass Storage).
pub enum ConnectedDevice {
    RoxV2(RoxV2Client<SerialPort>),
    Rox10(Rox10Client<SerialPort>),
    MassStorage(MassStorageDevice),
}

impl ConnectedDevice {
    pub fn max_track_points(&self) -> usize {
        match self {
            ConnectedDevice::RoxV2(_) | ConnectedDevice::Rox10(_) => 2000,
            ConnectedDevice::MassStorage(d) => d.model.max_track_points(),
        }
    }

    pub fn info(&mut self) -> Result<DeviceInfo, String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.device_info(),
            ConnectedDevice::Rox10(c) => c.device_info(),
            ConnectedDevice::MassStorage(d) => d.device_info(),
        }
    }

    pub fn list_routes(&mut self) -> Result<Vec<RouteSummary>, String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.list_routes(),
            ConnectedDevice::Rox10(c) => c.list_routes(),
            ConnectedDevice::MassStorage(d) => d.list_routes(),
        }
    }

    /// List recorded activities, or `None` if this isn't supported for the device yet.
    pub fn list_activities(&mut self) -> Result<Option<Vec<ActivitySummary>>, String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.list_activities().map(Some),
            ConnectedDevice::Rox10(_) | ConnectedDevice::MassStorage(_) => Ok(None),
        }
    }

    /// Client for everything around recorded activities, settings and totals.
    pub fn activity_client(&mut self) -> Result<&mut RoxV2Client<SerialPort>, String> {
        match self {
            ConnectedDevice::RoxV2(c) => Ok(c),
            _ => Err("This is only supported for ROX GPS 7.0 and 11.0 yet.".into()),
        }
    }

    pub fn download_route(&mut self, summary: &RouteSummary) -> Result<Route, String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.download_route(summary),
            ConnectedDevice::Rox10(c) => c.download_route(summary),
            ConnectedDevice::MassStorage(d) => d.download_route(&summary.id),
        }
    }

    pub fn upload_route(&mut self, route: &Route) -> Result<String, String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.upload_route(route),
            ConnectedDevice::Rox10(c) => c.upload_route(route),
            ConnectedDevice::MassStorage(d) => d.upload_route(route),
        }
    }

    pub fn delete_route(&mut self, id: &str) -> Result<(), String> {
        match self {
            ConnectedDevice::RoxV2(c) => c.delete_route(id),
            ConnectedDevice::Rox10(c) => c.delete_route(id),
            ConnectedDevice::MassStorage(d) => d.delete_route(id),
        }
    }
}

/// Discover all connected Sigma GPS devices (USB-Serial and USB Mass Storage).
pub fn discover_all() -> Vec<DiscoveredDevice> {
    let mut out = Vec::new();
    for s in discover_serial_devices() {
        out.push(DiscoveredDevice {
            model: s.model,
            transport_kind: "usb-serial",
            path: s.port_path,
            details: format!("VID:PID {:04X}:{:04X}", s.vid, s.pid),
        });
    }
    for m in discover_mass_storage_devices() {
        out.push(DiscoveredDevice {
            model: m.model,
            transport_kind: "mass-storage",
            path: m.mount_path.display().to_string(),
            details: "Tracks/".to_string(),
        });
    }
    out
}

/// Open a connected device via explicit `--port`, explicit `--mount`, or auto-detection.
pub fn open_device(
    port: Option<&str>,
    mount: Option<&str>,
    model_override: Option<DeviceModel>,
) -> Result<ConnectedDevice, String> {
    if let Some(m) = mount {
        let dev = MassStorageDevice::open(PathBuf::from(m), model_override)?;
        return Ok(ConnectedDevice::MassStorage(dev));
    }

    if let Some(p) = port {
        let serial = SerialPort::open(p)?;
        let model = model_override.unwrap_or(DeviceModel::Rox11);
        return match model {
            DeviceModel::Rox10 => {
                Ok(ConnectedDevice::Rox10(Rox10Client::new(serial, p.to_string())))
            }
            DeviceModel::Rox7 => Ok(ConnectedDevice::RoxV2(RoxV2Client::new(
                serial,
                DeviceModel::Rox7,
                p.to_string(),
            ))),
            _ => Ok(ConnectedDevice::RoxV2(RoxV2Client::new(
                serial,
                DeviceModel::Rox11,
                p.to_string(),
            ))),
        };
    }

    // Auto-detect
    let serials = discover_serial_devices();
    if let Some(first) = serials.into_iter().next() {
        let serial = SerialPort::open(&first.port_path)?;
        let model = model_override.unwrap_or(first.model);
        return match model {
            DeviceModel::Rox10 => {
                Ok(ConnectedDevice::Rox10(Rox10Client::new(serial, first.port_path)))
            }
            other => Ok(ConnectedDevice::RoxV2(RoxV2Client::new(serial, other, first.port_path))),
        };
    }

    let mounts = discover_mass_storage_devices();
    if let Some(first) = mounts.into_iter().next() {
        let dev = MassStorageDevice::open(first.mount_path, model_override.or(Some(first.model)))?;
        return Ok(ConnectedDevice::MassStorage(dev));
    }

    Err(format!(
        "No Sigma GPS device found. Plug in your device via a data-capable USB cable, \
         or pass --port {} (serial) or --mount {} (mass storage).",
        EXAMPLE_PORT, EXAMPLE_MOUNT
    ))
}
