mod device;
mod fit;
mod gpx;
mod model;
mod protocol;
mod time;
mod transport;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use crate::device::{discover_all, open_device};
use crate::gpx::{activity_to_gpx, from_gpx, to_gpx};
use crate::model::{sport_name, ActivityPoint, ActivitySummary, DeviceModel, RouteSummary};
use crate::time::{set_time_zone, utc_offset_s};

struct GlobalOpts {
    port: Option<String>,
    mount: Option<String>,
    model: Option<DeviceModel>,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {}", err);
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() || raw_args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return Ok(());
    }

    let mut opts = GlobalOpts {
        port: None,
        mount: None,
        model: None,
    };
    let mut positional = Vec::new();
    let mut i = 0;

    // Parse global flags anywhere before/after subcommand (keeping subcommand flags intact).
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--port" => {
                let val = raw_args
                    .get(i + 1)
                    .ok_or("Missing value for --port")?
                    .clone();
                opts.port = Some(val);
                i += 2;
            }
            "--mount" => {
                let val = raw_args
                    .get(i + 1)
                    .ok_or("Missing value for --mount")?
                    .clone();
                opts.mount = Some(val);
                i += 2;
            }
            "--model" => {
                let val = raw_args.get(i + 1).ok_or("Missing value for --model")?;
                let model = DeviceModel::from_cli_name(val).ok_or_else(|| {
                    format!(
                        "Unknown model '{}'. Supported: rox11, rox7, rox10, rox111, rox4, rox2, rox12, idfree, idtri",
                        val
                    )
                })?;
                opts.model = Some(model);
                i += 2;
            }
            _ => {
                positional.push(raw_args[i].clone());
                i += 1;
            }
        }
    }

    if positional.is_empty() {
        print_usage();
        return Ok(());
    }

    let cmd = positional[0].as_str();
    let sub = &positional[1..];

    match cmd {
        "scan" => cmd_scan(),
        "info" => cmd_info(&opts),
        "list" | "ls" => cmd_list(&opts),
        "download" | "dl" => match sub.first().map(String::as_str) {
            Some("activity" | "activities") => cmd_download_activity(&opts, &sub[1..]),
            _ => cmd_download(&opts, sub),
        },
        "upload" | "ul" => cmd_upload(&opts, sub),
        "delete" | "rm" => cmd_delete(&opts, sub),
        other => Err(format!("Unknown command '{}'. Run with --help for usage.", other)),
    }
}

fn cmd_scan() -> Result<(), String> {
    let devices = discover_all();
    if devices.is_empty() {
        println!("No Sigma GPS devices detected.");
        println!("Supported USB-Serial models:  ROX GPS 11.0 (1D9D:1051), ROX GPS 7.0 (1D9D:1050), ROX 10.0 GPS (0483:5740)");
        println!("Supported Mass-Storage models: ROX 11.1 EVO, ROX 4.0, ROX 2.0, ROX 12.0 SPORT, iD.FREE, iD.TRI");
        return Ok(());
    }
    println!("{:<24} {:<14} {:<34} {}", "MODEL", "TRANSPORT", "PATH", "DETAILS");
    for d in devices {
        println!(
            "{:<24} {:<14} {:<34} {}",
            d.model.display_name(),
            d.transport_kind,
            d.path,
            d.details
        );
    }
    Ok(())
}

fn cmd_info(opts: &GlobalOpts) -> Result<(), String> {
    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    let info = dev.info()?;
    println!("Model:      {}", info.model);
    println!("Serial:     {}", info.serial_number);
    println!("Firmware:   {}", info.firmware_version);
    println!("Connection: {}", info.connection);
    Ok(())
}

fn cmd_list(opts: &GlobalOpts) -> Result<(), String> {
    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    print_routes(&dev.list_routes()?);
    println!();
    // The device answers one header at a time (~0.2 s each), so a full log takes a while.
    eprintln!("Reading recorded activities...");
    match dev.list_activities()? {
        Some(activities) => print_activities(&activities),
        None => println!("Listing recorded activities is not supported for this device yet."),
    }
    Ok(())
}

fn print_routes(routes: &[RouteSummary]) {
    if routes.is_empty() {
        println!("No routes stored on device.");
        return;
    }
    println!("ROUTES ({})", routes.len());
    println!(
        "{:<18} {:<28} {:>9} {:>7} {:>7} {:>7}",
        "ID", "NAME", "DIST (km)", "UP (m)", "DN (m)", "POINTS"
    );
    for r in routes {
        println!(
            "{:<18} {:<28} {:>9.2} {:>7} {:>7} {:>7}",
            truncate(&r.id, 18),
            truncate(&r.name, 28),
            r.distance_m / 1000.0,
            r.ascent_m,
            r.descent_m,
            r.point_count
        );
    }
}

fn print_activities(activities: &[ActivitySummary]) {
    if activities.is_empty() {
        println!("No activities recorded on device.");
        return;
    }
    println!("ACTIVITIES ({})", activities.len());
    println!(
        "{:<5} {:<16} {:<16} {:>9} {:>9} {:>10} {:>10} {:>7} {:>7}",
        "NO", "START", "SPORT", "TIME", "DIST (km)", "AVG (km/h)", "MAX (km/h)", "UP (m)", "DN (m)"
    );
    for a in activities {
        println!(
            "{:<5} {:<16} {:<16} {:>9} {:>9.2} {:>10.1} {:>10.1} {:>7} {:>7}",
            a.number,
            a.start.to_string(),
            sport_name(a.sport_id),
            format_duration(a.duration_s),
            a.distance_m / 1000.0,
            a.avg_speed_kmh,
            a.max_speed_kmh,
            a.ascent_m,
            a.descent_m
        );
    }
}

fn format_duration(seconds: u32) -> String {
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

fn cmd_download(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut target: Option<String> = None;
    let mut output: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                let v = args.get(i + 1).ok_or("Missing value for -o/--output")?;
                output = Some(PathBuf::from(v));
                i += 2;
            }
            a if !a.starts_with('-') && target.is_none() => {
                target = Some(a.to_string());
                i += 1;
            }
            other => return Err(format!("Unexpected argument '{}' for download", other)),
        }
    }
    let target = target.ok_or("Usage: sigma-rox download <route-id | all> [-o <file-or-dir>]")?;

    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    let routes = dev.list_routes()?;

    if target.eq_ignore_ascii_case("all") {
        let out_dir = output.unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&out_dir)
            .map_err(|e| format!("Failed to create output directory {}: {}", out_dir.display(), e))?;
        if routes.is_empty() {
            println!("No routes on device.");
            return Ok(());
        }
        for summary in &routes {
            eprintln!("Downloading [{}] '{}' ({} pts)...", summary.id, summary.name, summary.point_count);
            let route = dev.download_route(summary)?;
            let filename = format!("{}.gpx", safe_stem(&route.name, &summary.id));
            let dest = out_dir.join(filename);
            fs::write(&dest, to_gpx(&route))
                .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))?;
            println!("Saved {}", dest.display());
        }
        return Ok(());
    }

    let summary = routes
        .iter()
        .find(|r| r.id == target || r.name.eq_ignore_ascii_case(&target))
        .ok_or_else(|| format!("Route '{}' not found on device. Run `sigma-rox list` to see IDs.", target))?;

    eprintln!(
        "Downloading [{}] '{}' ({} pts)...",
        summary.id, summary.name, summary.point_count
    );
    let route = dev.download_route(summary)?;
    let gpx_xml = to_gpx(&route);

    let dest = match output {
        Some(p) if p.is_dir() => p.join(format!("{}.gpx", safe_stem(&route.name, &summary.id))),
        Some(p) => p,
        None => PathBuf::from(format!("{}.gpx", safe_stem(&route.name, &summary.id))),
    };
    fs::write(&dest, gpx_xml)
        .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))?;
    println!(
        "Saved '{}' ({} points, {} waypoints) -> {}",
        route.name,
        route.points.len(),
        route.waypoints.len(),
        dest.display()
    );
    Ok(())
}

fn cmd_download_activity(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str =
        "Usage: sigma-rox download activity <number | all> [-o <file-or-dir>] [--tz <zone>]";
    let mut target: Option<String> = None;
    let mut output: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                output = Some(PathBuf::from(args.get(i + 1).ok_or("Missing value for -o/--output")?));
                i += 2;
            }
            "--tz" => {
                set_time_zone(args.get(i + 1).ok_or("Missing value for --tz")?)?;
                i += 2;
            }
            a if !a.starts_with('-') && target.is_none() => {
                target = Some(a.to_string());
                i += 1;
            }
            other => return Err(format!("Unexpected argument '{}'. {}", other, USAGE)),
        }
    }
    let target = target.ok_or(USAGE)?;
    let number = match target.as_str() {
        t if t.eq_ignore_ascii_case("all") => None,
        t => Some(t.parse::<usize>().map_err(|_| USAGE)?),
    };

    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    let count = dev.activity_count()?;

    if let Some(number) = number {
        if number == 0 || number > count {
            return Err(format!(
                "Activity {} not found, the device has {}. Run `sigma-rox list` to see them.",
                number, count
            ));
        }
        let summary = dev.activity(number)?;
        let dest = match output {
            Some(p) if p.is_dir() => p.join(activity_filename(&summary)),
            Some(p) => p,
            None => PathBuf::from(activity_filename(&summary)),
        };
        eprintln!("Downloading activity {} ({})...", number, summary.start);
        let segments = dev.download_activity(&summary)?;
        if segments.is_empty() {
            return Err(format!("Activity {} has no GPS positions to save as GPX.", number));
        }
        return save_activity(&summary, &segments, &dest);
    }

    let out_dir = output.unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Failed to create output directory {}: {}", out_dir.display(), e))?;
    for number in 1..=count {
        let summary = dev.activity(number)?;
        let dest = out_dir.join(activity_filename(&summary));
        // A long transfer can be interrupted, so running it again only fetches what's missing.
        if dest.exists() {
            println!("Skipped {} (already exists)", dest.display());
            continue;
        }
        eprintln!("Downloading activity {}/{} ({})...", number, count, summary.start);
        let segments = dev.download_activity(&summary)?;
        if segments.is_empty() {
            println!("Skipped activity {} (no GPS positions)", number);
            continue;
        }
        save_activity(&summary, &segments, &dest)?;
    }
    Ok(())
}

fn activity_filename(a: &ActivitySummary) -> String {
    let s = &a.start;
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}_{}.gpx",
        s.year,
        s.month,
        s.day,
        s.hour,
        s.minute,
        s.second,
        safe_stem(&sport_name(a.sport_id), "activity")
    )
}

fn save_activity(
    summary: &ActivitySummary,
    segments: &[Vec<ActivityPoint>],
    dest: &Path,
) -> Result<(), String> {
    let offset_s = utc_offset_s(&summary.start);
    fs::write(dest, activity_to_gpx(summary, segments, offset_s))
        .map_err(|e| format!("Failed to write {}: {}", dest.display(), e))?;
    println!(
        "Saved {} ({} points)",
        dest.display(),
        segments.iter().map(Vec::len).sum::<usize>()
    );
    // The device stores no time zone, so catch rides that were clearly recorded in another one.
    let offset_h = offset_s as f64 / 3600.0;
    if (offset_h - segments[0][0].lon / 15.0).abs() > 3.5 {
        eprintln!(
            "Warning: this ride was recorded far from the time zone used (UTC{:+}), so its times \
             may be hours off. Pass --tz, e.g. --tz America/New_York, to set the right one.",
            offset_h
        );
    }
    Ok(())
}

fn cmd_upload(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let mut input: Option<PathBuf> = None;
    let mut name_override: Option<String> = None;
    let mut desc_override: Option<String> = None;
    let mut max_points_override: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                name_override = Some(args.get(i + 1).ok_or("Missing value for --name")?.clone());
                i += 2;
            }
            "--desc" => {
                desc_override = Some(args.get(i + 1).ok_or("Missing value for --desc")?.clone());
                i += 2;
            }
            "--max-points" => {
                let v = args.get(i + 1).ok_or("Missing value for --max-points")?;
                let n: usize = v
                    .parse()
                    .map_err(|_| format!("Invalid --max-points value '{}'", v))?;
                max_points_override = Some(n);
                i += 2;
            }
            a if !a.starts_with('-') && input.is_none() => {
                input = Some(PathBuf::from(a));
                i += 1;
            }
            other => return Err(format!("Unexpected argument '{}' for upload", other)),
        }
    }

    let input = input.ok_or("Usage: sigma-rox upload <file.gpx> [--name <name>] [--desc <desc>] [--max-points <n>]")?;
    let fallback_name = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Route");
    let xml = fs::read_to_string(&input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;
    let mut route = from_gpx(&xml, fallback_name)?;

    if let Some(n) = name_override {
        route.name = n;
    }
    if let Some(d) = desc_override {
        route.description = d;
    }

    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    let max_pts = max_points_override.unwrap_or_else(|| dev.max_track_points());
    let orig_pts = route.points.len();
    route.finalize_for_upload(max_pts);

    if route.points.len() < orig_pts {
        eprintln!(
            "Simplified track from {} to {} points (device limit: {}).",
            orig_pts,
            route.points.len(),
            max_pts
        );
    }

    eprintln!(
        "Uploading '{}' ({:.2} km, +{} m / -{} m, {} pts, {} wpts)...",
        route.name,
        route.distance_m / 1000.0,
        route.ascent_m,
        route.descent_m,
        route.points.len(),
        route.waypoints.len()
    );
    let assigned_id = dev.upload_route(&route)?;
    println!("Uploaded route '{}' (device ID: {})", route.name, assigned_id);
    Ok(())
}

fn cmd_delete(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let id = args
        .first()
        .ok_or("Usage: sigma-rox delete <route-id>")?;
    let mut dev = open_device(opts.port.as_deref(), opts.mount.as_deref(), opts.model)?;
    dev.delete_route(id)?;
    println!("Deleted route '{}'.", id);
    Ok(())
}

fn safe_stem(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn print_usage() {
    let bin = Path::new(&env::args().next().unwrap_or_else(|| "sigma-rox".into()))
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sigma-rox")
        .to_string();
    println!(
        "\
{bin} - Access Sigma GPS bike computers over USB to manage routes

USAGE:
    {bin} [GLOBAL OPTIONS] <COMMAND> [ARGS]

COMMANDS:
    scan                                Scan for connected Sigma GPS devices
    info                                Show connected device model, serial & firmware
    list                                List routes and recorded activities on the device
    download <id | all> [-o <path>]     Download route(s) as GPX 1.1
    download activity <no | all> [-o <path>] [--tz <zone>]
                                        Download recorded activities as GPX 1.1 (ROX 7/11 only)
      --tz <zone>                         Time zone of the device clock, e.g. America/New_York
                                          (default: this computer's)
    upload <file.gpx> [OPTIONS]         Upload a GPX route onto the device
      --name <name>                       Override route name
      --desc <desc>                       Override route description
      --max-points <n>                    Max track points (default: 2000 for ROX 7/10/11)
    delete <id>                         Delete a route from the device

GLOBAL OPTIONS:
    --port <path>       Use explicit USB serial port (e.g. /dev/cu.usbmodem14101)
    --mount <dir>       Use explicit USB mass-storage mount (e.g. /Volumes/ROX_111)
    --model <model>     Override device model (rox11, rox7, rox10, rox111, rox4, rox2, rox12, idfree, idtri)
    -h, --help          Show this help

SUPPORTED DEVICES:
    USB-Serial:    SIGMA ROX GPS 11.0 (1D9D:1051), ROX GPS 7.0 (1D9D:1050), ROX 10.0 GPS (0483:5740)
    Mass Storage:  SIGMA ROX 11.1 EVO, ROX 4.0, ROX 2.0, ROX 12.0 SPORT, iD.FREE, iD.TRI"
    );
}
