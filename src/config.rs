//! Commands for the settings and sport profiles: backup, restore, settings and pages.

use std::fs;
use std::path::{Path, PathBuf};

use crate::activities::write_file;
use crate::protocol::frame::SerialTransport;
use crate::protocol::rox_v2::RoxV2Client;
use crate::protocol::settings_codec::{
    change_page, change_setting, describe_page, describe_settings, page_help, profile_name,
    switch_page_off, PAGE_COUNT, PROFILE_COUNT, PROFILE_SIZE, SETTINGS_SIZE,
};
use crate::GlobalOpts;

const BACKUP_TITLE: &str = "# Backup of a SIGMA ROX GPS 7.0 made by sigma-rox";

/// Settings and sport profiles exactly as stored on the device.
#[derive(Debug, PartialEq)]
struct Backup {
    settings: Vec<u8>,
    profiles: Vec<Vec<u8>>,
}

impl Backup {
    fn read<T: SerialTransport>(client: &mut RoxV2Client<T>) -> Result<Self, String> {
        Ok(Self {
            settings: client.read_settings()?,
            profiles: (1..=PROFILE_COUNT)
                .map(|n| client.read_profile(n))
                .collect::<Result<_, _>>()?,
        })
    }

    /// The raw blocks as hex, with comments that tell what is in them.
    fn to_text(&self) -> String {
        let mut out = format!("{}\n\nsettings = {}\n", BACKUP_TITLE, to_hex(&self.settings));
        for (key, value) in describe_settings(&self.settings) {
            out.push_str(&format!("#   {} = {}\n", key, value));
        }
        for (i, profile) in self.profiles.iter().enumerate() {
            out.push_str(&format!("\nprofile{} = {}\n", i + 1, to_hex(profile)));
            for line in describe_pages(profile) {
                out.push_str(&format!("#   {}\n", line));
            }
        }
        out
    }

    fn from_text(text: &str) -> Result<Self, String> {
        if !text.starts_with(BACKUP_TITLE) {
            return Err("This is not a sigma-rox backup.".into());
        }
        let block = |key: &str, size: usize| {
            text.lines()
                .filter_map(|l| l.split_once(" = "))
                .find(|(k, _)| *k == key)
                .and_then(|(_, hex)| from_hex(hex.trim()))
                .filter(|b| b.len() == size)
                .ok_or_else(|| {
                    format!("The backup is damaged: '{}' is missing or incomplete.", key)
                })
        };
        Ok(Self {
            settings: block("settings", SETTINGS_SIZE)?,
            profiles: (1..=PROFILE_COUNT)
                .map(|n| block(&format!("profile{}", n), PROFILE_SIZE))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Write whatever differs from the device, and return the names of the changed blocks.
    fn restore<T: SerialTransport>(
        &self,
        client: &mut RoxV2Client<T>,
    ) -> Result<Vec<String>, String> {
        let current = Self::read(client)?;
        let mut changed = Vec::new();
        if current.settings != self.settings {
            client.write_settings(&self.settings)?;
            changed.push("settings".to_string());
        }
        for (i, profile) in self.profiles.iter().enumerate() {
            if current.profiles[i] != *profile {
                client.write_profile(i as u8 + 1, profile)?;
                changed.push(format!("sport profile {}", i + 1));
            }
        }
        Ok(changed)
    }
}

pub fn cmd_backup(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let dest = match args {
        [] => PathBuf::from("rox-backup.txt"),
        [flag, path] if flag == "-o" || flag == "--output" => PathBuf::from(path),
        _ => return Err("Usage: sigma-rox backup [-o <file>]".into()),
    };
    if dest.exists() {
        return Err(format!("{} already exists. Pass another file with -o.", dest.display()));
    }
    let backup = Backup::read(opts.open()?.activity_client()?)?;
    write_file(&dest, backup.to_text().as_bytes())?;
    println!("Saved the settings and {} sport profiles to {}", PROFILE_COUNT, dest.display());
    Ok(())
}

pub fn cmd_restore(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    let [path] = args else { return Err("Usage: sigma-rox restore <file>".into()) };
    let text = fs::read_to_string(Path::new(path))
        .map_err(|e| format!("Failed to read {}: {}", path, e))?;
    let backup = Backup::from_text(&text)?;
    let changed = backup.restore(opts.open()?.activity_client()?)?;
    match changed.is_empty() {
        true => println!("The device already matches the backup."),
        false => println!("Restored {}.", changed.join(", ")),
    }
    Ok(())
}

pub fn cmd_settings(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: sigma-rox settings [set <name>=<value>...]";
    let changes: Vec<(&str, &str)> = match args.split_first() {
        None => Vec::new(),
        Some((set, rest)) if set == "set" && !rest.is_empty() => {
            rest.iter().map(|a| a.split_once('=').ok_or(USAGE)).collect::<Result<_, _>>()?
        }
        _ => return Err(USAGE.into()),
    };
    // Find mistakes before talking to the device.
    for (key, value) in &changes {
        change_setting(&mut [0; SETTINGS_SIZE], key, value)?;
    }

    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    let old = client.read_settings()?;
    if changes.is_empty() {
        for (key, value) in describe_settings(&old) {
            println!("{:<20}{}", key, value);
        }
        return Ok(());
    }

    let mut new = old.clone();
    for (key, value) in &changes {
        change_setting(&mut new, key, value)?;
    }
    if new == old {
        println!("The device already has these settings.");
        return Ok(());
    }
    client.write_settings(&new)?;
    for (before, after) in describe_settings(&old).iter().zip(describe_settings(&new)) {
        if before.1 != after.1 {
            println!("{}: {} -> {}", after.0, before.1, after.1);
        }
    }
    Ok(())
}

pub fn cmd_pages(opts: &GlobalOpts, args: &[String]) -> Result<(), String> {
    const USAGE: &str = "Usage: sigma-rox pages [help | set <profile> <page> <layout> <value,...> \
                         | set <profile> <page> off]";
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (profile_no, page, change) = match args[..] {
        ["help"] => {
            println!("{}", page_help());
            return Ok(());
        }
        [] => {
            let mut dev = opts.open()?;
            let client = dev.activity_client()?;
            for number in 1..=PROFILE_COUNT {
                let profile = client.read_profile(number)?;
                println!("PROFILE {} ({})", number, profile_name(&profile));
                for line in describe_pages(&profile) {
                    println!("  {}", line);
                }
            }
            return Ok(());
        }
        ["set", profile, page, "off"] => (profile, page, None),
        ["set", profile, page, layout, values] => {
            let layout: u8 = layout.parse().map_err(|_| USAGE)?;
            (profile, page, Some((layout, values.split(',').collect::<Vec<_>>())))
        }
        _ => return Err(USAGE.into()),
    };
    let profile_no: u8 = profile_no.parse().map_err(|_| USAGE)?;
    let page: usize = page.parse().map_err(|_| USAGE)?;
    if !(1..=PROFILE_COUNT).contains(&profile_no) || !(1..=PAGE_COUNT).contains(&page) {
        return Err(format!(
            "There are profiles 1 to {} with pages 1 to {}.",
            PROFILE_COUNT, PAGE_COUNT
        ));
    }
    let apply = |profile: &mut [u8]| match &change {
        Some((layout, values)) => change_page(profile, page, *layout, values),
        None => switch_page_off(profile, page),
    };
    // Find mistakes before talking to the device.
    apply(&mut [0; PROFILE_SIZE])?;

    let mut dev = opts.open()?;
    let client = dev.activity_client()?;
    let old = client.read_profile(profile_no)?;
    let mut new = old.clone();
    apply(&mut new)?;
    if new == old {
        println!("The page already looks like this.");
        return Ok(());
    }
    client.write_profile(profile_no, &new)?;
    println!("Profile {} ({})", profile_no, profile_name(&new));
    println!("  before: {}", describe_pages(&old)[page - 1]);
    println!("  now:    {}", describe_pages(&new)[page - 1]);
    Ok(())
}

fn describe_pages(profile: &[u8]) -> Vec<String> {
    (1..=PAGE_COUNT)
        .map(|page| match describe_page(profile, page) {
            Some((layout, values)) => {
                format!("page {}: layout {}: {}", page, layout, values.join(","))
            }
            None => format!("page {}: off", page),
        })
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeviceModel;
    use crate::protocol::rox_v2::tests::MockRox11;
    use crate::protocol::settings_codec::tests::{sample_profile, sample_settings};

    #[test]
    fn backup_roundtrip_and_restore() {
        let mut mock = MockRox11::new();
        mock.settings = sample_settings();
        mock.profiles = vec![sample_profile(); 3];
        let mut client = RoxV2Client::new(mock, DeviceModel::Rox7, "mock".into());
        let backup = Backup::read(&mut client).unwrap();
        let text = backup.to_text();
        assert!(text.contains("#   recording-interval = 10s\n"));
        assert!(text.contains("#   page 3: layout 9: gradient,ascent,altitude-graph\n"));
        assert_eq!(Backup::from_text(&text).unwrap(), backup);
        assert!(Backup::from_text(&text.replace("profile3 = 0", "profile3 = ")).is_err());
        assert!(Backup::from_text("settings = 00").is_err());

        assert!(backup.restore(&mut client).unwrap().is_empty());
        client.transport.settings[48] = 67;
        client.transport.profiles[1][22] = 1;
        assert_eq!(backup.restore(&mut client).unwrap(), ["settings", "sport profile 2"]);
        assert_eq!(Backup::read(&mut client).unwrap(), backup);
    }
}
