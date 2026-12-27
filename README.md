# sigma-rox

A command line tool for **SIGMA ROX and iD GPS bike computers**. It talks to the device over USB,
without SIGMA Data Center or a SIGMA account, on macOS, Linux and Windows.

- **Activities:** download your recorded rides as GPX or FIT, and sync only the new ones
- **Routes:** list, download, upload and delete routes as GPX
- **Settings:** back up, restore and change the device settings and data pages
- **No dependencies:** plain Rust, nothing else to install

This is an unofficial project and not affiliated with SIGMA. The serial protocol was worked out from
SIGMA Data Center.

## Quick start

On macOS and Linux, install it with [Homebrew](https://brew.sh):

```bash
brew install webo/tap/sigma-rox
```

Or download a build from the [releases](https://git.onwebo.de/Webo/sigma-rox/-/releases). To build it
yourself, you need a [Rust toolchain](https://rustup.rs). In this folder, run:

```bash
cargo install --path .
```

Then connect the bike computer over USB and download your rides into `./activities`:

```bash
sigma-rox scan
sigma-rox sync
```

`sigma-rox --help` lists every command and option.

## Supported devices

| Model | Connection | Routes | Activities | Settings |
| :--- | :--- | :---: | :---: | :---: |
| ROX GPS 7.0 | USB serial | ✓ | ✓ | ✓ |
| ROX GPS 11.0 | USB serial | ✓ | ✓ | – |
| ROX 10.0 GPS | USB serial | ✓ | – | – |
| ROX 11.1 EVO, ROX 4.0, ROX 2.0 | USB drive | ✓ | – | – |
| ROX 12.0 SPORT | USB drive | ✓ | – | – |
| iD.FREE, iD.TRI | USB drive | ✓ | – | – |

**Only the ROX GPS 7.0 has been tried on real hardware.** Downloading activities and reading and
changing settings are confirmed on it. Support for the other models is only covered by automated
tests, if at all.

These commands have not been tried on any real device yet: `pages set`, `clear-activities`, and
restoring sport profiles with `restore`. They follow what SIGMA Data Center sends.

**The Windows version has not been tried with a device yet**, only with the automated tests. It needs
Windows 10 or newer, which should recognize the serial models without an extra driver.

## Activities

*ROX GPS 7.0 and 11.0*

```bash
# Download new activities into ./activities
sigma-rox sync

# The same as FIT files, into another folder
sigma-rox sync ~/rides --format fit

# List what is on the device, then show all details of activity 12
sigma-rox list
sigma-rox show 12

# Download one activity, or all of them
sigma-rox download activity 12 -o ride.gpx
sigma-rox download activity all -o ./activities/
```

The first `sync` downloads everything, which takes about 4 seconds per hour of riding. You can
interrupt it, and the next run continues where it stopped. On the ROX GPS 7.0, `sync` also shows the
device's lifetime totals and free memory.

### File formats

| `--format` | Contents |
| :--- | :--- |
| `gpx` (default) | The track, for activities with GPS positions |
| `fit` | Also works for activities without GPS positions |
| `raw` | Everything the device stores, as a `.roxlog` file |

Raw files can be converted later, without the device:

```bash
sigma-rox convert ride.roxlog --format fit
```

### Time zones

The device stores ride times without a time zone, so downloads assume the zone of your computer. For
rides recorded elsewhere, pass the zone the device clock was set to:

```bash
sigma-rox sync --tz America/New_York
```

## Routes

*All supported devices*

```bash
# Download route 1, or all routes
sigma-rox download 1 -o route.gpx
sigma-rox download all -o ./routes/

# Upload a GPX file, and delete a route
sigma-rox upload my-ride.gpx --name "Weekend Loop"
sigma-rox delete 1
```

`sigma-rox list` shows the route IDs. The ROX 7.0, 10.0 and 11.0 get at most 2000 track points per
route by default; longer routes are simplified. `--max-points` changes the limit.

## Settings

*ROX GPS 7.0*

Make a backup before you change anything:

```bash
sigma-rox backup -o rox-backup.txt
sigma-rox restore rox-backup.txt
```

```bash
# Show and change settings
sigma-rox settings
sigma-rox settings set time-zone=US-Eastern recording-interval=10s

# Show the data pages, and list the possible layouts and values
sigma-rox pages
sigma-rox pages help

# Change page 4 of sport profile 1, or switch it off
sigma-rox pages set 1 4 8 track,speed,clock
sigma-rox pages set 1 4 off
```

Changes are read back from the device to check that it stored them. The clock itself can't be set
over USB, only its time zone and summer time.

### Clearing the activity memory

> [!WARNING]
> This deletes **all** activities from the device. It can't delete single ones.

`clear-activities` first checks that the folder has a complete raw copy of every activity, and then
asks for confirmation:

```bash
sigma-rox sync ./raw --format raw
sigma-rox clear-activities ./raw
```

## Choosing a device

The tool finds the device by itself. If it doesn't, name the port or the mounted drive:

```bash
sigma-rox --port /dev/cu.usbmodem14101 --model rox11 list
sigma-rox --mount /Volumes/ROX_111 list
```

On Windows, the port is a name like `COM3`, and the drive is its letter, such as `E:`.

<details>
<summary>How devices are recognized</summary>

| Model | Recognized by | Route format |
| :--- | :--- | :--- |
| ROX GPS 11.0 | USB ID `1D9D:1051` | Binary protocol, tracks and waypoints |
| ROX GPS 7.0 | USB ID `1D9D:1050` | Binary protocol, tracks and waypoints |
| ROX 10.0 GPS | USB ID `0483:5740` | Binary protocol, tracks |
| ROX 11.1 EVO | Volume `ROX_111` | `Tracks/*.fit` |
| ROX 4.0 | Volume `ROX_4` | `Tracks/*.fit` |
| ROX 2.0 | Volume `ROX_2` | `Tracks/*.fit` |
| ROX 12.0 SPORT | Volume `ROX12` | `Tracks/*.gpx` and `*.fit` |
| iD.FREE, iD.TRI | Volume with a `Device.fit` | `Tracks/*.fit` |

The serial devices use USB CDC-ACM at 19200 baud, 8N1.

</details>

## Development

```bash
cargo test
```

The tests run without a device, against simulated ones that can also lose, delay or damage their
replies. On macOS and Linux, `tests/virtual_port.rs` also runs the program itself against a
simulated ROX on a virtual serial port, which takes about 12 seconds.

GitLab also checks the formatting (`cargo fmt`) and `cargo clippy`, and runs the tests on Linux and
Windows. It has no Mac, so run `cargo test` on one after changing the serial port code.

To publish a release, set the version in `Cargo.toml` and push a matching tag, such as `v0.1.0`.
GitLab then builds the program for macOS, Linux and Windows and creates the release.

Then update the Homebrew formula: run `./update.sh 0.2.0` with the new version in
[homebrew-tap](https://github.com/Webo/homebrew-tap), and commit and push the change.

The code is organized like this:

| Path | Contents |
| :--- | :--- |
| `src/main.rs` | Command line and route commands |
| `src/activities.rs`, `src/config.rs` | Activity and settings commands |
| `src/device/` | Finding and opening devices, USB drive models |
| `src/protocol/` | The serial protocol and its data formats |
| `src/transport/` | Serial port access on macOS, Linux and Windows |
| `src/time.rs`, `src/time/` | Dates and time zones |
| `src/gpx.rs`, `src/fit.rs` | Reading and writing GPX and FIT |
| `tests/` | Tests of the whole program on a virtual serial port |
| `ci/` | Scripts for the builds and releases on GitLab |

## License

[MIT](LICENSE)
