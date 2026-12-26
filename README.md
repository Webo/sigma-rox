# sigma-rox

Zero-dependency Rust CLI for accessing **SIGMA GPS bike computers** over USB to inspect devices and list, download, upload, and delete routes (GPX 1.1), and to list and download recorded activities.

## Supported Devices

| Model | USB Transport | Identification | Route Format |
| :--- | :--- | :--- | :--- |
| **SIGMA ROX GPS 11.0** | USB-Serial (CDC-ACM, 19200 8N1) | VID `1D9D`, PID `1051` | Binary XOR protocol (tracks + waypoints) |
| **SIGMA ROX GPS 7.0** | USB-Serial (CDC-ACM, 19200 8N1) | VID `1D9D`, PID `1050` | Binary XOR protocol (tracks + waypoints) |
| **SIGMA ROX 10.0 GPS** | USB-Serial (CDC-ACM, 19200 8N1) | VID `0483`, PID `5740` | Binary XOR protocol (tracks) |
| **SIGMA ROX 11.1 EVO** | USB Mass Storage | Volume `ROX_111` | `Tracks/*.fit` |
| **SIGMA ROX 4.0** | USB Mass Storage | Volume `ROX_4` | `Tracks/*.fit` |
| **SIGMA ROX 2.0** | USB Mass Storage | Volume `ROX_2` | `Tracks/*.fit` |
| **SIGMA ROX 12.0 SPORT** | USB Mass Storage | Volume `ROX12` | `Tracks/*.gpx` / `*.fit` |
| **SIGMA iD.FREE / iD.TRI** | USB Mass Storage | Volume containing `Device.fit` | `Tracks/*.fit` |

## Build

```bash
cargo build --release
```

## Usage

```bash
# Scan for connected USB-Serial and USB Mass Storage Sigma GPS devices
./target/release/sigma-rox scan

# Show connected device model, serial number, and firmware version
./target/release/sigma-rox info

# List all routes and recorded activities on the device
# (activities: ROX GPS 7.0 and 11.0 only)
./target/release/sigma-rox list

# Download a specific route by ID (or name) as GPX 1.1
./target/release/sigma-rox download 1 -o route.gpx

# Download all routes into a directory
./target/release/sigma-rox download all -o ./routes/

# Download recorded activity number 12 (see `list`) as GPX 1.1
# (ROX GPS 7.0 and 11.0 only)
./target/release/sigma-rox download activity 12 -o ride.gpx

# Download all recorded activities; files that already exist are skipped
./target/release/sigma-rox download activity all -o ./activities/

# Upload a GPX route onto the device (auto-simplifies >2000 pts on ROX 7/10/11)
./target/release/sigma-rox upload my-ride.gpx --name "Weekend Loop"

# Delete a route from the device
./target/release/sigma-rox delete 1
```

The device stores ride times without a time zone. Downloads assume this computer's zone; for
rides recorded elsewhere, pass the zone the device clock was set to:

```bash
./target/release/sigma-rox download activity 12 --tz America/New_York
```

You can also target a specific port or mount manually:

```bash
./target/release/sigma-rox --port /dev/cu.usbmodem14101 --model rox11 list
./target/release/sigma-rox --mount /Volumes/ROX_111 list
```
