//! Commands for recorded activities: download, sync, show, convert and clear.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::fit::encode_activity_fit;
use crate::gpx::activity_to_gpx;
use crate::model::{sport_name, ActivitySummary, DeviceModel, SlopeStats};
use crate::protocol::activity_codec::{decode_laps, decode_log_header, RawActivity};
use crate::protocol::frame::SerialTransport;
use crate::protocol::rox_v2::RoxV2Client;
use crate::protocol::settings_codec::{decode_memory, decode_totals, recording_interval_s};
use crate::time::{set_time_zone, utc_offset_s};
use crate::{format_duration, safe_stem, GlobalOpts};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Gpx,
    Fit,
    Raw,
}

impl Format {
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "gpx" => Ok(Format::Gpx),
            "fit" => Ok(Format::Fit),
            "raw" => Ok(Format::Raw),
            other => Err(format!("Unknown format '{}'. Use gpx, fit or raw.", other)),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Gpx => "gpx",
            Format::Fit => "fit",
            Format::Raw => "roxlog",
        }
    }
}

struct Args {
    target: Option<String>,
    output: Option<PathBuf>,
    format: Format,
}

impl Args {
    fn parse(args: &[String], usage: &str) -> Result<Self, String> {
        let mut out = Args { target: None, output: None, format: Format::Gpx };
        let mut i = 0;
        while i < args.len() {
            let value = || args.get(i + 1).ok_or_else(|| format!("Missing value for {}", args[i]));
            match args[i].as_str() {
                "-o" | "--output" => out.output = Some(PathBuf::from(value()?)),
                "--tz" => set_time_zone(value()?)?,
                "--format" => out.format = Format::parse(value()?)?,
                a if !a.starts_with('-') && out.target.is_none() => {
                    out.target = Some(a.to_string());
                    i += 1;
                    continue;
                }
                other => return Err(format!("Unexpected argument '{}'. {}", other, usage)),
            }
            i += 2;
        }
        Ok(out)
    }
}

pub fn cmd_download(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: sigma-rox download activity <number | all> [-o <file-or-dir>] \
                         [--format gpx|fit|raw] [--tz <zone>]";
    let args = Args::parse(args, USAGE)?;
    let target = args.target.ok_or(USAGE)?;
    let number = match target.as_str() {
        t if t.eq_ignore_ascii_case("all") => None,
        t => Some(t.parse::<usize>().map_err(|_| USAGE)?),
    };

    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    let count = client.activity_count()?;

    if let Some(number) = number {
        check_number(number, count)?;
        let summary = client.activity(number)?;
        let dest = destination(args.output, &summary, args.format);
        eprintln!("Downloading activity {} ({})...", number, summary.start);
        let raw = client.download_activity(number)?;
        if !save(&raw, &dest, args.format)? {
            return Err(format!("Activity {} has no GPS positions to save as GPX.", number));
        }
        return Ok(());
    }

    let out_dir = args.output.unwrap_or_else(|| PathBuf::from("."));
    create_dir(&out_dir)?;
    for number in 1..=count {
        let summary = client.activity(number)?;
        let dest = out_dir.join(filename(&summary, args.format));
        // A long transfer can be interrupted, so running it again only fetches what's missing.
        if dest.exists() {
            println!("Skipped {} (already exists)", dest.display());
            continue;
        }
        eprintln!("Downloading activity {}/{} ({})...", number, count, summary.start);
        if !save(&client.download_activity(number)?, &dest, args.format)? {
            println!("Skipped activity {} (no GPS positions)", number);
        }
    }
    Ok(())
}

pub fn cmd_sync(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: sigma-rox sync [<dir>] [--format gpx|fit|raw] [--tz <zone>]";
    let args = Args::parse(args, USAGE)?;
    let dir = match (args.target, args.output) {
        (Some(_), Some(_)) => return Err(USAGE.into()),
        (dir, output) => dir.map(PathBuf::from).or(output),
    };
    let dir = dir.unwrap_or_else(|| PathBuf::from("activities"));

    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    create_dir(&dir)?;
    let saved = sync(client, &dir, args.format)?;
    match saved {
        0 => println!("No new activities."),
        n => println!("Saved {} new {}.", n, if n == 1 { "activity" } else { "activities" }),
    }
    if client.model() == DeviceModel::Rox7 {
        println!();
        print_device_status(client)?;
    }
    Ok(())
}

/// Download the activities that aren't in `dir` yet, and return how many were saved.
fn sync<T: SerialTransport>(
    client: &mut RoxV2Client<T>,
    dir: &Path,
    format: Format,
) -> Result<usize, String> {
    let count = client.activity_count()?;
    let first = match SyncState::load(dir, format) {
        // New activities are added at the end, so if the last one synced is still in its place,
        // everything before it is done.
        Some(s) if (1..=count).contains(&s.number) && client.activity(s.number)?.guid == s.guid => {
            s.number + 1
        }
        _ => 1,
    };

    // Looking first tells how many there are to download, which can take a long time.
    if first <= count {
        eprintln!("Looking for new activities...");
    }
    let mut new = Vec::new();
    let mut last = None;
    for number in first..=count {
        let summary = client.activity(number)?;
        last = Some(SyncState::of(&summary));
        if !dir.join(filename(&summary, format)).exists() {
            new.push(summary);
        }
    }

    let started = Instant::now();
    let total: u64 = new.iter().map(|s| s.record_count as u64).sum();
    let (mut done, mut saved) = (0, 0);
    for (i, summary) in new.iter().enumerate() {
        let remaining = match done {
            0 => String::new(),
            _ => {
                let seconds = started.elapsed().as_secs() * (total - done) / done;
                format!(", about {} min left", seconds.div_ceil(60))
            }
        };
        eprintln!("Downloading {}/{} ({}{})...", i + 1, new.len(), summary.start, remaining);
        let raw = client.download_activity(summary.number)?;
        if save(&raw, &dir.join(filename(summary, format)), format)? {
            saved += 1;
        } else {
            println!("Skipped activity {} (no GPS positions)", summary.number);
        }
        SyncState::of(summary).save(dir, format)?;
        done += summary.record_count as u64;
    }
    if let Some(last) = last {
        last.save(dir, format)?;
    }
    Ok(saved)
}

/// The last activity of the device that a folder is up to date with, kept for each file format.
#[derive(Debug, PartialEq)]
struct SyncState {
    number: usize,
    guid: [u8; 16],
}

impl SyncState {
    fn path(dir: &Path, format: Format) -> PathBuf {
        dir.join(format!(".sync-{}", format.extension()))
    }

    fn of(summary: &ActivitySummary) -> Self {
        Self { number: summary.number, guid: summary.guid }
    }

    /// `None` if there is no usable state, which only makes the next sync slower.
    fn load(dir: &Path, format: Format) -> Option<Self> {
        let text = fs::read_to_string(Self::path(dir, format)).ok()?;
        let (number, guid) = text.trim().split_once(' ')?;
        let guid = u128::from_str_radix(guid, 16).ok()?.to_be_bytes();
        Some(Self { number: number.parse().ok()?, guid })
    }

    fn save(&self, dir: &Path, format: Format) -> Result<(), String> {
        let guid = u128::from_be_bytes(self.guid);
        write_file(&Self::path(dir, format), format!("{} {:032x}\n", self.number, guid).as_bytes())
    }
}

fn print_device_status<T: SerialTransport>(client: &mut RoxV2Client<T>) -> Result<(), String> {
    let count = client.activity_count()?;
    let totals = decode_totals(&client.read_totals()?);
    let settings = client.read_settings()?;
    let interval = recording_interval_s(&settings);
    let (free_percent, free_s) = decode_memory(&client.read_memory()?, interval.unwrap_or(1));

    println!("Lifetime totals of the device:");
    println!("  Activities:  {} ({} still stored)", totals.activity_count, count);
    println!("  Distance:    {:.1} km", totals.distance_m as f64 / 1000.0);
    println!("  Riding time: {} h", format_duration(totals.duration_s));
    println!("  Ascent:      {} m", totals.ascent_m);
    println!("  Descent:     {} m", totals.descent_m);
    println!("  Calories:    {} kcal", totals.calories);
    match interval {
        Some(s) => println!(
            "Free memory: {} %, enough for about {} h of riding (recording every {} s)",
            free_percent,
            free_s / 3600,
            s
        ),
        None => println!("Free memory: {} %", free_percent),
    }
    Ok(())
}

pub fn cmd_show(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: sigma-rox show <number>";
    let [number] = args else { return Err(USAGE.into()) };
    let number: usize = number.parse().map_err(|_| USAGE)?;
    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    check_number(number, client.activity_count()?)?;
    let a = client.activity(number)?;
    let laps = decode_laps(&client.read_manual_laps(&a)?);
    let auto_laps = decode_laps(&client.read_auto_laps(&a)?);

    println!("Activity {}: {}, {}", number, sport_name(a.sport_id), a.start);
    let row = |name: &str, value: String| println!("  {:<16}{}", name, value);
    row(
        "Riding time",
        format!(
            "{} h ({} h with pauses)",
            format_duration(a.duration_s),
            format_duration(a.elapsed_s)
        ),
    );
    row("Distance", format!("{:.2} km", a.distance_m / 1000.0));
    row(
        "Speed",
        format!("{:.1} km/h average, {:.1} km/h maximum", a.avg_speed_kmh, a.max_speed_kmh),
    );
    row("Calories", format!("{} kcal", a.calories));
    row("Ascent, descent", format!("{} m up, {} m down", a.ascent_m, a.descent_m));
    row("Altitude", format!("{} m average, {} m maximum", a.avg_altitude_m, a.max_altitude_m));
    row(
        "Temperature",
        format!(
            "{:.1} °C average, {:.1} to {:.1} °C",
            a.avg_temperature_c, a.min_temperature_c, a.max_temperature_c
        ),
    );
    print_slope("Uphill", &a.uphill);
    print_slope("Downhill", &a.downhill);
    // The last lap ends with the recording, so a single one says nothing new.
    for (title, laps) in [("LAPS", laps), ("AUTOMATIC LAPS", auto_laps)] {
        if laps.len() < 2 {
            continue;
        }
        println!("\n{} ({})", title, laps.len());
        println!(
            "{:<5} {:>9} {:>9} {:>10} {:>10} {:>7} {:>7} {:>6}",
            "NO", "TIME", "DIST (km)", "AVG (km/h)", "MAX (km/h)", "UP (m)", "DN (m)", "KCAL"
        );
        for (i, l) in laps.iter().enumerate() {
            println!(
                "{:<5} {:>9} {:>9.2} {:>10.1} {:>10.1} {:>7} {:>7} {:>6}",
                i + 1,
                format_duration((l.duration_ms / 1000) as u32),
                l.distance_m / 1000.0,
                l.avg_speed_kmh,
                l.max_speed_kmh,
                l.ascent_m,
                l.descent_m,
                l.calories
            );
        }
    }
    Ok(())
}

fn print_slope(name: &str, s: &SlopeStats) {
    println!(
        "  {:<16}{:.2} km in {} h, {:.1} km/h average, gradient {} % average, {} % maximum, \
         {} m/min average, {} m/min maximum",
        name,
        s.distance_m / 1000.0,
        format_duration(s.duration_s),
        s.avg_speed_kmh,
        s.avg_gradient_pct,
        s.max_gradient_pct,
        s.avg_climb_rate,
        s.max_climb_rate
    );
}

pub fn cmd_convert(args: &[String]) -> Result<(), String> {
    const USAGE: &str =
        "Usage: sigma-rox convert <file.roxlog> [-o <file-or-dir>] [--format gpx|fit] [--tz <zone>]";
    let args = Args::parse(args, USAGE)?;
    let input = PathBuf::from(args.target.ok_or(USAGE)?);
    if args.format == Format::Raw {
        return Err(USAGE.into());
    }
    let raw = read_raw(&input)?;
    let output = args.output.unwrap_or_else(|| input.with_extension(args.format.extension()));
    let dest = destination(Some(output), &raw.summary(0)?, args.format);
    if !save(&raw, &dest, args.format)? {
        return Err("This activity has no GPS positions to save as GPX.".into());
    }
    Ok(())
}

pub fn cmd_clear(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let [dir] = args else {
        return Err("Usage: sigma-rox clear-activities <dir with raw copies>".into());
    };
    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    clear(client, Path::new(dir), &mut io::stdin().lock())
}

/// Delete all activities from the device, if `dir` has a complete raw copy of each and the
/// user confirms.
fn clear<T: SerialTransport>(
    client: &mut RoxV2Client<T>,
    dir: &Path,
    input: &mut dyn BufRead,
) -> Result<(), String> {
    let count = client.activity_count()?;
    if count == 0 {
        println!("The device has no activities.");
        return Ok(());
    }
    eprintln!("Checking the copies of {} activities...", count);
    for number in 1..=count {
        let header = client.read_log_header(number)?;
        let summary = decode_log_header(&header, number)?;
        let path = dir.join(filename(&summary, Format::Raw));
        let is_copied = read_raw(&path).is_ok_and(|raw| raw.header == header);
        if !is_copied {
            return Err(format!(
                "Nothing was deleted, because {} doesn't have a complete copy of activity {} ({}). \
                 Run `sigma-rox sync {} --format raw` first.",
                dir.display(),
                number,
                summary.start,
                dir.display()
            ));
        }
    }

    println!("{} has a complete copy of all {} activities.", dir.display(), count);
    println!("They will be deleted from the device, which can't be undone.");
    let answer = format!("delete {}", count);
    print!("Type \"{}\" to continue: ", answer);
    io::stdout().flush().ok();
    let mut line = String::new();
    input.read_line(&mut line).map_err(|e| format!("Failed to read the answer: {}", e))?;
    if line.trim() != answer {
        return Err("Nothing was deleted.".into());
    }
    client.delete_all_activities()?;
    println!("Deleted {} activities from the device.", count);
    Ok(())
}

fn read_raw(path: &Path) -> Result<RawActivity, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    RawActivity::from_bytes(&bytes).map_err(|e| format!("{}: {}", path.display(), e))
}

fn check_number(number: usize, count: usize) -> Result<(), String> {
    if number == 0 || number > count {
        return Err(format!(
            "Activity {} not found, the device has {}. Run `sigma-rox list` to see them.",
            number, count
        ));
    }
    Ok(())
}

fn destination(output: Option<PathBuf>, summary: &ActivitySummary, format: Format) -> PathBuf {
    match output {
        Some(p) if p.is_dir() => p.join(filename(summary, format)),
        Some(p) => p,
        None => PathBuf::from(filename(summary, format)),
    }
}

fn filename(a: &ActivitySummary, format: Format) -> String {
    let s = &a.start;
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}_{}.{}",
        s.year,
        s.month,
        s.day,
        s.hour,
        s.minute,
        s.second,
        safe_stem(&sport_name(a.sport_id), "activity"),
        format.extension()
    )
}

/// Save an activity, or return `false` if it has no GPS positions and the format needs them.
fn save(raw: &RawActivity, dest: &Path, format: Format) -> Result<bool, String> {
    let summary = raw.summary(0)?;
    let segments = raw.segments()?;
    let offset_s = utc_offset_s(&summary.start);
    let bytes = match format {
        Format::Gpx if segments.is_empty() => return Ok(false),
        Format::Gpx => activity_to_gpx(&summary, &segments, offset_s).into_bytes(),
        Format::Fit => {
            encode_activity_fit(&summary, &segments, &decode_laps(&raw.manual_laps), offset_s)
        }
        Format::Raw => raw.to_bytes(),
    };
    write_file(dest, &bytes)?;
    println!("Saved {} ({} points)", dest.display(), segments.iter().map(Vec::len).sum::<usize>());

    // The device stores no time zone, so catch rides that were clearly recorded in another one.
    let offset_h = offset_s as f64 / 3600.0;
    let is_far = segments.first().is_some_and(|s| (offset_h - s[0].lon / 15.0).abs() > 3.5);
    if is_far && format != Format::Raw {
        eprintln!(
            "Warning: this ride was recorded far from the time zone used (UTC{:+}), so its times \
             may be hours off. Pass --tz, e.g. --tz America/New_York, to set the right one.",
            offset_h
        );
    }
    Ok(true)
}

fn create_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create output directory {}: {}", dir.display(), e))
}

/// Write a file in one step, so that an interrupted run never leaves a partial one that later
/// counts as downloaded.
pub fn write_file(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut partial = dest.as_os_str().to_owned();
    partial.push(".part");
    fs::write(&partial, bytes)
        .and_then(|_| fs::rename(&partial, dest))
        .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::activity_codec::tests::{sample_header, sample_lap, sample_record};
    use crate::protocol::faults::{Fault, FaultyLine};
    use crate::protocol::rox_v2::tests::MockRox11;

    /// Activity headers that differ in their ID and start time.
    fn header(id: u8) -> Vec<u8> {
        let mut h = sample_header(204);
        h[0] = id;
        h[47] = id;
        h
    }

    fn client(ids: &[u8]) -> RoxV2Client<MockRox11> {
        let mut mock = MockRox11::new();
        mock.logs = ids.iter().map(|&id| header(id)).collect();
        mock.log_records = vec![sample_record(48, 4); 100];
        mock.laps = vec![sample_lap(10, 20), sample_lap(30, 40)];
        RoxV2Client::new(mock, DeviceModel::Rox7, "mock".into())
    }

    /// Fresh folder below the system's temporary one.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sigma-rox-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn sync_saves_only_new_activities() {
        let dir = temp_dir("sync");
        let mut c = client(&[1, 2]);
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 2);
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 0);

        // Only what was recorded since counts as new, not files removed on purpose.
        let first = dir.join(filename(&c.activity(1).unwrap(), Format::Gpx));
        fs::remove_file(&first).unwrap();
        c.transport.logs.push(header(3));
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 1);
        assert!(!first.exists());

        // Every format has its own state.
        assert_eq!(sync(&mut c, &dir, Format::Fit).unwrap(), 3);

        // After the device was cleared, numbers start over.
        c.transport.logs = vec![header(4), header(5), header(6), header(7)];
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 4);
        // Without a state, existing files are kept. The one missing is fetched.
        fs::remove_file(SyncState::path(&dir, Format::Gpx)).unwrap();
        fs::remove_file(dir.join(filename(&c.activity(2).unwrap(), Format::Gpx))).unwrap();
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 1);
        c.transport.logs.clear();
        assert_eq!(sync(&mut c, &dir, Format::Gpx).unwrap(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn interrupted_sync_continues() {
        let dir = temp_dir("interrupted");
        let mut c = client(&[1, 2, 3]);
        c.transport.logs[1][28] = 99; // the mock refuses to send this one
        let broken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sync(&mut c, &dir, Format::Gpx)
        }));
        assert!(broken.is_err());
        assert_eq!(SyncState::load(&dir, Format::Gpx).unwrap().number, 1);
        assert_eq!(sync(&mut client(&[1, 2, 3]), &dir, Format::Gpx).unwrap(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sync_continues_after_unplugging() {
        // The requests of a sync: 0 is the count, 1 and 2 are the headers, then each download
        // takes one for the header, three for the records and one for the laps.
        for (request, saved) in [(0, 0), (2, 0), (5, 0), (7, 0), (8, 1), (10, 1), (12, 1)] {
            let dir = temp_dir(&format!("unplugged-{}", request));
            let line =
                FaultyLine::new(client(&[1, 2]).transport, &[(request, Fault::Unplugged(7))]);
            let mut c = RoxV2Client::new(line, DeviceModel::Rox7, "mock".into());
            assert!(sync(&mut c, &dir, Format::Gpx).is_err());
            let files = |ext: &str| {
                let entries = fs::read_dir(&dir).unwrap().flatten();
                entries.filter(|e| e.path().extension().is_some_and(|x| x == ext)).count()
            };
            assert_eq!((files("gpx"), files("part")), (saved, 0), "request {}", request);
            assert_eq!(sync(&mut client(&[1, 2]), &dir, Format::Gpx), Ok(2 - saved));
            assert_eq!(files("gpx"), 2);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn clear_needs_complete_copies_and_confirmation() {
        let dir = temp_dir("clear");
        let mut c = client(&[1, 2]);
        // Copies in another format don't count.
        sync(&mut c, &dir, Format::Gpx).unwrap();
        assert!(clear(&mut c, &dir, &mut "delete 2".as_bytes()).is_err());
        sync(&mut c, &dir, Format::Raw).unwrap();
        for answer in ["", "yes", "delete 1"] {
            assert!(clear(&mut c, &dir, &mut answer.as_bytes()).is_err());
        }
        // A damaged copy or one of another activity doesn't count either.
        let path = dir.join(filename(&c.activity(2).unwrap(), Format::Raw));
        let good = fs::read(&path).unwrap();
        fs::write(&path, &good[..good.len() - 1]).unwrap();
        assert!(clear(&mut c, &dir, &mut "delete 2".as_bytes()).is_err());
        let mut other =
            read_raw(&dir.join(filename(&c.activity(1).unwrap(), Format::Raw))).unwrap();
        other.header[47] = 2;
        fs::write(&path, other.to_bytes()).unwrap();
        assert!(clear(&mut c, &dir, &mut "delete 2".as_bytes()).is_err());
        assert_eq!(c.activity_count().unwrap(), 2);

        fs::write(&path, good).unwrap();
        clear(&mut c, &dir, &mut "delete 2\n".as_bytes()).unwrap();
        assert_eq!(c.activity_count().unwrap(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}
