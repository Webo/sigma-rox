//! USB Mass Storage driver for newer Sigma GPS devices:
//! - ROX 11.1 EVO (volume `ROX_111`)
//! - ROX 4.0 (volume `ROX_4`)
//! - ROX 2.0 (volume `ROX_2`)
//! - ROX 12.0 SPORT (volume `ROX12`)
//! - iD.FREE / iD.TRI (contains `Device.fit`)
//!
//! Routes are stored in `<mount>/Tracks/` as `.fit` (or `.gpx` on ROX 12.0).

use std::fs;
use std::path::{Path, PathBuf};

use crate::fit::{decode_course_fit, encode_course_fit};
use crate::gpx::{from_gpx, to_gpx};
use crate::model::{DeviceInfo, DeviceModel, Route, RouteSummary};

#[derive(Debug, Clone)]
pub struct DiscoveredMassStorage {
    pub model: DeviceModel,
    pub mount_path: PathBuf,
}

pub struct MassStorageDevice {
    pub model: DeviceModel,
    pub mount_path: PathBuf,
}

impl MassStorageDevice {
    pub fn open(mount_path: PathBuf, model_override: Option<DeviceModel>) -> Result<Self, String> {
        // On Windows, "E:" alone means the current folder of that drive.
        #[cfg(windows)]
        let mount_path = match mount_path.to_str() {
            Some(drive) if drive.len() == 2 && drive.ends_with(':') => {
                PathBuf::from(format!("{}\\", drive))
            }
            _ => mount_path,
        };
        if !mount_path.is_dir() {
            return Err(format!(
                "Mount path '{}' does not exist or is not a directory",
                mount_path.display()
            ));
        }
        let model = model_override
            .or_else(|| detect_model_from_mount(&mount_path))
            .unwrap_or(DeviceModel::MassStorageGeneric);
        Ok(Self { model, mount_path })
    }

    pub fn tracks_dir(&self) -> PathBuf {
        self.mount_path.join("Tracks")
    }

    pub fn device_info(&self) -> Result<DeviceInfo, String> {
        // Attempt to read ROX12 properties if present; otherwise report mount info.
        let mut serial = String::from("(mass storage)");
        let mut fw = String::from("(unknown)");
        let rox12_props = self.mount_path.join("device.properties");
        if let Ok(text) = fs::read_to_string(&rox12_props) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    match k.trim() {
                        "SerialNumber" => serial = v.trim().to_string(),
                        "OSVersion" => fw = v.trim().to_string(),
                        _ => {}
                    }
                }
            }
        }
        Ok(DeviceInfo {
            model: self.model,
            serial_number: serial,
            firmware_version: fw,
            connection: self.mount_path.display().to_string(),
        })
    }

    pub fn list_routes(&self) -> Result<Vec<RouteSummary>, String> {
        let dir = self.tracks_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to read {}: {}", dir.display(), e))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension()
                            .and_then(|s| s.to_str())
                            .map(|s| s.to_ascii_lowercase())
                            .as_deref(),
                        Some("fit") | Some("gpx")
                    )
            })
            .collect();
        entries.sort();

        let mut summaries = Vec::new();
        for path in entries {
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&fname);
            let route = read_route_file(&path, stem)?;
            let (start_lat, start_lon) =
                route.points.first().map(|p| (p.lat, p.lon)).unwrap_or((0.0, 0.0));
            summaries.push(RouteSummary {
                id: fname,
                name: route.name,
                description: route.description,
                distance_m: route.distance_m,
                ascent_m: route.ascent_m,
                descent_m: route.descent_m,
                rating: route.rating,
                point_count: route.points.len(),
                start_lat,
                start_lon,
                guid: route.guid,
                modified_ms: route.modified_ms,
            });
        }
        Ok(summaries)
    }

    pub fn download_route(&self, id: &str) -> Result<Route, String> {
        let path = self.tracks_dir().join(id);
        if !path.is_file() {
            return Err(format!(
                "Route file '{}' not found in {}",
                id,
                self.tracks_dir().display()
            ));
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(id);
        let mut route = read_route_file(&path, stem)?;
        route.id = id.to_string();
        Ok(route)
    }

    pub fn upload_route(&self, route: &Route) -> Result<String, String> {
        let dir = self.tracks_dir();
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create {}: {}", dir.display(), e))?;
        let safe_name = sanitize_filename(&route.name);
        if self.model == DeviceModel::Rox12 {
            let filename = format!("{}.gpx", safe_name);
            let dest = dir.join(&filename);
            fs::write(&dest, to_gpx(route))
                .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))?;
            Ok(filename)
        } else {
            let filename = format!("{}.fit", safe_name);
            let dest = dir.join(&filename);
            let fit_bytes = encode_course_fit(route);
            fs::write(&dest, fit_bytes)
                .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))?;
            Ok(filename)
        }
    }

    pub fn delete_route(&self, id: &str) -> Result<(), String> {
        let path = self.tracks_dir().join(id);
        if !path.is_file() {
            return Err(format!("Route file '{}' not found", path.display()));
        }
        fs::remove_file(&path).map_err(|e| format!("Failed to delete {}: {}", path.display(), e))
    }
}

fn read_route_file(path: &Path, stem: &str) -> Result<Route, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "gpx" {
        let xml = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        from_gpx(&xml, stem)
    } else {
        let bytes =
            fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        decode_course_fit(&bytes, stem)
    }
}

pub fn discover_mass_storage_devices() -> Vec<DiscoveredMassStorage> {
    let mut found = Vec::new();
    #[cfg_attr(windows, allow(unused_mut))]
    let mut roots: Vec<PathBuf> = Vec::new();

    // On Windows, the drives themselves are the mounts.
    #[cfg(windows)]
    for drive in windows::drives() {
        if let Some(model) = detect_model_from_mount(&drive) {
            found.push(DiscoveredMassStorage { model, mount_path: drive });
        }
    }

    #[cfg(target_os = "macos")]
    {
        roots.push(PathBuf::from("/Volumes"));
    }
    #[cfg(target_os = "linux")]
    {
        roots.push(PathBuf::from("/media"));
        roots.push(PathBuf::from("/run/media"));
        roots.push(PathBuf::from("/mnt"));
        if let Ok(user) = std::env::var("USER") {
            roots.push(PathBuf::from("/media").join(&user));
            roots.push(PathBuf::from("/run/media").join(&user));
        }
    }

    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(model) = detect_model_from_mount(&path) {
                found.push(DiscoveredMassStorage { model, mount_path: path });
            }
        }
    }
    found
}

/// The name of a mounted volume, which is its folder name on macOS and Linux.
fn volume_name(path: &Path) -> String {
    #[cfg(windows)]
    if let Some(label) = windows::volume_label(path) {
        return label;
    }
    path.file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string()
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const SEM_FAILCRITICALERRORS: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn SetErrorMode(mode: u32) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial_number: *mut u32,
            max_component_len: *mut u32,
            flags: *mut u32,
            file_system: *mut u16,
            file_system_len: u32,
        ) -> i32;
    }

    /// The roots of all local drives, such as `E:\`. Some USB drives count as fixed ones.
    pub fn drives() -> Vec<PathBuf> {
        // Otherwise Windows shows a dialog for card readers without a card.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char)))
            .filter(|root| {
                let kind = unsafe { GetDriveTypeW(wide(root).as_ptr()) };
                kind == DRIVE_REMOVABLE || kind == DRIVE_FIXED
            })
            .collect()
    }

    /// The label of a drive, or `None` if `path` isn't the root of one.
    pub fn volume_label(path: &Path) -> Option<String> {
        if path.parent().is_some() {
            return None;
        }
        let mut label = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(
                wide(path).as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            )
        };
        let len = label.iter().position(|&c| c == 0)?;
        (ok != 0).then(|| String::from_utf16_lossy(&label[..len]))
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_drives() {
            let drives = drives();
            assert!(drives.iter().any(|d| volume_label(d).is_some()), "{:?}", drives);
            assert_eq!(volume_label(Path::new(r"C:\Windows")), None);
        }
    }
}

/// Detect Sigma Mass Storage models using the same markers as SIGMA Data Center's
/// `MassStorageHandler.supportedMassStorageDevices`:
/// `ROX_111`, `ROX_4`, `ROX_2`, `ROX12`, or `Device.fit` + `Tracks/`.
pub fn detect_model_from_mount(path: &Path) -> Option<DeviceModel> {
    let upper = volume_name(path).to_ascii_uppercase();
    if upper == "ROX_111" || upper == "ROX 11.1 EVO" {
        return Some(DeviceModel::Rox111Evo);
    }
    if upper == "ROX_4" || upper == "ROX 4.0" {
        return Some(DeviceModel::Rox4);
    }
    if upper == "ROX_2" || upper == "ROX 2.0" {
        return Some(DeviceModel::Rox2);
    }
    if upper == "ROX12" || upper == "ROX_12" {
        return Some(DeviceModel::Rox12);
    }
    if path.join("Device.fit").is_file() {
        if upper.contains("TRI") {
            return Some(DeviceModel::IdTri);
        }
        if upper.contains("FREE") {
            return Some(DeviceModel::IdFree);
        }
        return Some(DeviceModel::MassStorageGeneric);
    }
    None
}

fn sanitize_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "route".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RoutePoint;

    #[test]
    fn mass_storage_fit_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("sigma_rox_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mount = tmp.join("ROX_111");
        fs::create_dir_all(&mount).unwrap();

        let dev = MassStorageDevice::open(mount.clone(), None).unwrap();
        assert_eq!(dev.model, DeviceModel::Rox111Evo);

        let mut route = Route {
            id: String::new(),
            name: "Sunday Ride".into(),
            description: String::new(),
            distance_m: 0.0,
            ascent_m: 0,
            descent_m: 0,
            rating: 0,
            guid: String::new(),
            modified_ms: 1_735_000_000_000,
            points: vec![
                RoutePoint { lat: 48.10, lon: 11.50, altitude_m: 510.0, waypoint_index: 0 },
                RoutePoint { lat: 48.11, lon: 11.52, altitude_m: 545.0, waypoint_index: 0 },
            ],
            waypoints: vec![],
        };
        route.finalize_for_upload(50_000);

        let fname = dev.upload_route(&route).unwrap();
        assert_eq!(fname, "Sunday_Ride.fit");

        let list = dev.list_routes().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Sunday Ride");
        assert_eq!(list[0].point_count, 2);

        let dl = dev.download_route(&fname).unwrap();
        assert_eq!(dl.points.len(), 2);

        dev.delete_route(&fname).unwrap();
        assert!(dev.list_routes().unwrap().is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
