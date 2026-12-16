use crate::common::{Result, write_file};
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const REPO_URL: &str = "https://github.com/stremio-lightning-app/stremio-lightning";

pub fn bump_version(new_version: &str) -> Result<()> {
    bump_version_in(&crate::common::root(), new_version)
}

pub fn bump_version_in(root: &Path, new_version: &str) -> Result<()> {
    if !is_valid_semver(new_version) {
        return Err(
            format!("invalid version format: {new_version}. Must be semver like X.Y.Z").into(),
        );
    }

    let metainfo_path = root.join(format!("assets/{}.metainfo.xml", crate::APP_ID));
    ensure_metainfo_release(&metainfo_path, new_version, &today_utc_iso(), root)?;

    println!("Bumping version to {new_version}...");

    let workspace_toml = root.join("Cargo.toml");
    if workspace_toml.is_file() {
        update_toml_section_version(&workspace_toml, "[workspace.package]", new_version, root)?;
    }

    let crates_dir = root.join("crates");
    if crates_dir.is_dir() {
        let mut cargo_files: Vec<_> = fs::read_dir(&crates_dir)?
            .filter_map(|entry| entry.ok().map(|e| e.path().join("Cargo.toml")))
            .filter(|path| path.is_file())
            .collect();
        cargo_files.sort();
        for cargo_toml in cargo_files {
            update_toml_section_version(&cargo_toml, "[package]", new_version, root)?;
        }
    }

    let info_plist = root.join("assets/macos/Info.plist");
    if info_plist.is_file() {
        update_info_plist_version(&info_plist, new_version, root)?;
    }

    Ok(())
}

pub fn is_valid_semver(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };

    let mut parts = core.split('.');
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let valid_core = matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c), None) if digits(a) && digits(b) && digits(c)
    );
    valid_core
        && pre.is_none_or(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        })
}

pub fn has_dated_metainfo_release(metainfo: &str, version: &str) -> bool {
    let version_attr = format!("version=\"{version}\"");
    let mut rest = metainfo;

    while let Some(start) = rest.find("<release") {
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            break;
        };
        let tag = &after[..=end];
        if tag.contains(&version_attr) && has_iso_date_attr(tag) {
            return true;
        }
        rest = &after[end + 1..];
    }

    false
}

fn ensure_metainfo_release(path: &Path, new_version: &str, date: &str, root: &Path) -> Result<()> {
    let metainfo = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    if has_dated_metainfo_release(&metainfo, new_version) {
        return Ok(());
    }

    let needle = "<releases>";
    let Some(pos) = metainfo.find(needle) else {
        return Err(format!("missing <releases> element in {}", path.display()).into());
    };
    let nl = if metainfo.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let entry = format!(
        "{nl}    <release version=\"{new_version}\" date=\"{date}\">{nl}\
         \x20     <url>{REPO_URL}/releases/tag/v{new_version}</url>{nl}\
         \x20     <description>{nl}\
         \x20       <p>Release {new_version}. See the GitHub release page for full release notes.</p>{nl}\
         \x20     </description>{nl}\
         \x20   </release>"
    );
    let insert_at = pos + needle.len();
    let mut updated = String::with_capacity(metainfo.len() + entry.len());
    updated.push_str(&metainfo[..insert_at]);
    updated.push_str(&entry);
    updated.push_str(&metainfo[insert_at..]);
    write_file(path, updated)?;
    println!(
        "Updated {}",
        path.strip_prefix(root).unwrap_or(path).display()
    );
    Ok(())
}

fn today_utc_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    utc_date_from_unix_secs(secs)
}

fn utc_date_from_unix_secs(secs: u64) -> String {
    // Civil date from Unix days (Howard Hinnant's algorithm) to avoid pulling a chrono dependency.
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn has_iso_date_attr(tag: &str) -> bool {
    let Some(tail) = tag.split_once("date=\"").map(|(_, t)| t) else {
        return false;
    };
    let Some(date) = tail.split('"').next() else {
        return false;
    };
    let b = date.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4]
            .iter()
            .chain(&b[5..7])
            .chain(&b[8..10])
            .all(u8::is_ascii_digit)
}

fn update_toml_section_version(
    path: &Path,
    section: &str,
    new_version: &str,
    root: &Path,
) -> Result<()> {
    let content = fs::read_to_string(path)?;
    let line_ending = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let trailing_newline = content.ends_with('\n');
    let mut in_section = false;
    let mut updated = false;
    let mut lines: Vec<String> = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == section;
            lines.push(line.to_string());
            continue;
        }
        if in_section
            && !updated
            && let Some(rest) = trimmed.strip_prefix("version")
            && rest.trim_start().starts_with('=')
        {
            let replacement = format!("version = \"{new_version}\"");
            if line != replacement {
                updated = true;
            }
            lines.push(replacement);
            continue;
        }
        lines.push(line.to_string());
    }

    if updated {
        let mut out = lines.join(line_ending);
        if trailing_newline {
            out.push_str(line_ending);
        }
        write_file(path, out)?;
        println!(
            "Updated {}",
            path.strip_prefix(root).unwrap_or(path).display()
        );
    }

    Ok(())
}

fn update_info_plist_version(path: &Path, new_version: &str, root: &Path) -> Result<()> {
    let original = fs::read_to_string(path)?;
    let mut updated = original.clone();
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        updated = replace_plist_string_after_key(&updated, key, new_version);
    }

    if updated != original {
        write_file(path, updated)?;
        println!(
            "Updated {}",
            path.strip_prefix(root).unwrap_or(path).display()
        );
    }

    Ok(())
}

fn replace_plist_string_after_key(plist: &str, key: &str, new_value: &str) -> String {
    let needle = format!("<key>{key}</key>");
    let Some(key_pos) = plist.find(&needle) else {
        return plist.to_string();
    };
    let after_key = &plist[key_pos + needle.len()..];
    let Some(open_rel) = after_key.find("<string>") else {
        return plist.to_string();
    };
    let value_start = key_pos + needle.len() + open_rel + "<string>".len();
    let Some(close_rel) = plist[value_start..].find("</string>") else {
        return plist.to_string();
    };
    let value_end = value_start + close_rel;

    let mut out = String::with_capacity(plist.len() + new_value.len());
    out.push_str(&plist[..value_start]);
    out.push_str(new_value);
    out.push_str(&plist[value_end..]);
    out
}

#[cfg(test)]
#[path = "bump_version_tests.rs"]
mod tests;
