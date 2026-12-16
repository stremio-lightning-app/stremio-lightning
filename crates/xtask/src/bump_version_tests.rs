use super::*;

fn temp_root(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "stremio-lightning-xtask-{name}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn validates_semver_strings() {
    assert!(is_valid_semver("0.1.5"));
    assert!(is_valid_semver("1.2.3-rc.1"));
    assert!(!is_valid_semver("0.1"));
    assert!(!is_valid_semver("v0.1.5"));
    assert!(!is_valid_semver("0.1.5-"));
    assert!(!is_valid_semver("0.1.5+meta"));
}

#[test]
fn checks_dated_release_in_metainfo() {
    let xml = r#"<releases><release version="0.1.5" date="2026-07-25"></release></releases>"#;
    assert!(has_dated_metainfo_release(xml, "0.1.5"));
    assert!(!has_dated_metainfo_release(xml, "0.1.6"));
    assert!(!has_dated_metainfo_release(
        r#"<release version="0.1.5" date="2026-7-25">"#,
        "0.1.5"
    ));
}

#[test]
fn converts_unix_seconds_to_utc_iso_date() {
    assert_eq!(utc_date_from_unix_secs(0), "1970-01-01");
    assert_eq!(utc_date_from_unix_secs(1_709_164_800), "2024-02-29");
    assert_eq!(utc_date_from_unix_secs(1_797_379_200), "2026-12-16");
}

#[test]
fn bumps_workspace_manifest_and_plist_while_preserving_workspace_inheritance() {
    let root = temp_root("bump");
    write_file(
        root.join("assets/io.github.stremio_lightning_app.stremio-lightning.metainfo.xml"),
        r#"<component><releases><release version="0.2.0" date="2026-11-13"/></releases></component>"#,
    )
    .unwrap();
    write_file(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/xtask\"]\n\n[workspace.package]\nversion = \"0.1.4\"\n",
    )
    .unwrap();
    write_file(
        root.join("crates/stremio-lightning/Cargo.toml"),
        "[package]\nname = \"stremio-lightning\"\nversion.workspace = true\n\n[dependencies]\nserde = { version = \"0.1.4\" }\n",
    )
    .unwrap();
    write_file(
        root.join("assets/macos/Info.plist"),
        "<dict>\n  <key>CFBundleShortVersionString</key>\n  <string>0.1.4</string>\n  <key>CFBundleVersion</key>\n  <string>0.1.4</string>\n</dict>\n",
    )
    .unwrap();

    bump_version_in(&root, "0.2.0").unwrap();

    let ws_toml = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(ws_toml.contains("version = \"0.2.0\""));

    let native_toml = fs::read_to_string(root.join("crates/stremio-lightning/Cargo.toml")).unwrap();
    assert!(native_toml.contains("version.workspace = true"));
    assert!(native_toml.contains("serde = { version = \"0.1.4\" }"));

    let plist = fs::read_to_string(root.join("assets/macos/Info.plist")).unwrap();
    assert_eq!(plist.matches("<string>0.2.0</string>").count(), 2);

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn inserts_missing_metainfo_release_automatically() {
    let root = temp_root("auto-insert-release");
    let metainfo_path =
        root.join("assets/io.github.stremio_lightning_app.stremio-lightning.metainfo.xml");
    write_file(
        &metainfo_path,
        "<component>\n  <releases>\n    <release version=\"0.1.5\" date=\"2026-07-25\"/>\n  </releases>\n</component>\n",
    )
    .unwrap();

    bump_version_in(&root, "0.9.9").unwrap();

    let updated = fs::read_to_string(&metainfo_path).unwrap();
    assert!(has_dated_metainfo_release(&updated, "0.9.9"));
    assert!(updated.contains("releases/tag/v0.9.9"));
    assert!(updated.contains("version=\"0.1.5\""));

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn rejects_metainfo_without_releases_tag() {
    let root = temp_root("missing-releases-tag");
    write_file(
        root.join("assets/io.github.stremio_lightning_app.stremio-lightning.metainfo.xml"),
        "<component></component>",
    )
    .unwrap();

    let err = bump_version_in(&root, "0.9.9").unwrap_err().to_string();
    assert!(err.contains("missing <releases> element"));

    fs::remove_dir_all(&root).unwrap();
}
