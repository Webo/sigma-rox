# sigma-rox

Zero-dependency Rust CLI for accessing **SIGMA GPS bike computers** over USB to manage routes (GPX 1.1), download recorded activities (GPX, FIT), and back up or change the settings.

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

# Upload a GPX route onto the device (auto-simplifies >2000 pts on ROX 7/10/11)
./target/release/sigma-rox upload my-ride.gpx --name "Weekend Loop"

# Delete a route from the device
./target/release/sigma-rox delete 1
```

### Recorded activities (ROX GPS 7.0 and 11.0)

```bash
# Download only new activities into ./activities, and show the device's lifetime totals and
# free memory (totals and memory: ROX GPS 7.0 only)
./target/release/sigma-rox sync

# The same as FIT files, into another folder
./target/release/sigma-rox sync ~/rides --format fit

# Show all details of activity number 12 (see `list`): gradients, calories, laps...
./target/release/sigma-rox show 12

# Download a single activity, or all of them
./target/release/sigma-rox download activity 12 -o ride.gpx
./target/release/sigma-rox download activity all -o ./activities/ --format fit
```

The first `sync` downloads everything, which takes about 4 s per hour of riding. It can be
interrupted and continues where it stopped. Activities without GPS positions can only be saved
as FIT or raw.

`--format raw` saves everything the device stores as a `.roxlog` file, which can be converted later:

```bash
./target/release/sigma-rox convert ride.roxlog --format fit
```

The device stores ride times without a time zone. Downloads assume this computer's zone; for
rides recorded elsewhere, pass the zone the device clock was set to:

```bash
./target/release/sigma-rox sync --tz America/New_York
```

### Settings (ROX GPS 7.0)

```bash
# Save the settings and the three sport profiles to a text file, and write them back
./target/release/sigma-rox backup -o rox-backup.txt
./target/release/sigma-rox restore rox-backup.txt

# Show and change settings
./target/release/sigma-rox settings
./target/release/sigma-rox settings set time-zone=US-Eastern recording-interval=10s

# Show the data pages, list the possible layouts and values, and change a page
./target/release/sigma-rox pages
./target/release/sigma-rox pages help
./target/release/sigma-rox pages set 1 4 8 track,speed,clock
./target/release/sigma-rox pages set 1 4 off
```

Changes are read back from the device to check that it stored them. The clock itself can't be
set over USB, only its time zone and summer time.

### Clearing the memory (ROX GPS 7.0)

The device can only delete all activities at once. `clear-activities` does that after checking
that the folder has a complete raw copy of every one, and asking for confirmation:

```bash
./target/release/sigma-rox sync ./raw --format raw
./target/release/sigma-rox clear-activities ./raw
```

**Not tried on a real device yet:** `pages set`, `clear-activities`, and restoring sport profiles
with `restore`. They follow what SIGMA Data Center sends.

### Choosing a device

You can also target a specific port or mount manually:

```bash
./target/release/sigma-rox --port /dev/cu.usbmodem14101 --model rox11 list
./target/release/sigma-rox --mount /Volumes/ROX_111 list
```
