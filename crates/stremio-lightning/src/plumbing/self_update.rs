//! Runtime install-type detection, SHA-256 verified downloads, and OS-specific update apply.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

const USER_AGENT: &str = "stremio-lightning-updater";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstallKind {
    WindowsSetup,
    WindowsPortable,
    LinuxAppImage(PathBuf),
    MacosDmg,
    ExternalManaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpdateAsset {
    pub(crate) url: String,
    pub(crate) sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApplyOutcome {
    ExitToInstall,
    OpenedInstaller,
}

impl InstallKind {
    pub(crate) fn asset_key(&self) -> Option<&'static str> {
        match self {
            Self::WindowsSetup => Some("windows-setup"),
            Self::WindowsPortable => Some("windows-portable"),
            Self::LinuxAppImage(_) => Some("linux-appimage"),
            Self::MacosDmg => Some("macos-dmg"),
            Self::ExternalManaged => None,
        }
    }

    pub(crate) fn stage_path(&self, version: &str) -> Option<PathBuf> {
        let safe: String = version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let tmp = std::env::temp_dir();
        match self {
            Self::WindowsSetup => Some(tmp.join(format!("stremio-lightning-{safe}-setup.exe"))),
            Self::WindowsPortable => {
                Some(tmp.join(format!("stremio-lightning-{safe}-portable.zip")))
            }
            Self::LinuxAppImage(path) => {
                let mut staged = path.as_os_str().to_os_string();
                staged.push(".new");
                Some(PathBuf::from(staged))
            }
            Self::MacosDmg => Some(tmp.join(format!("stremio-lightning-{safe}.dmg"))),
            Self::ExternalManaged => None,
        }
    }
}

pub(crate) fn detect_install_kind() -> InstallKind {
    if cfg!(target_os = "windows") {
        let is_setup = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("unins000.exe").is_file()))
            .unwrap_or(false);
        return if is_setup {
            InstallKind::WindowsSetup
        } else {
            InstallKind::WindowsPortable
        };
    }
    if cfg!(target_os = "macos") {
        return InstallKind::MacosDmg;
    }
    if cfg!(target_os = "linux") && !Path::new("/.flatpak-info").exists() {
        if let Some(path) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
            return InstallKind::LinuxAppImage(PathBuf::from(path));
        }
    }
    InstallKind::ExternalManaged
}

pub(crate) fn validate_asset(url: &str, sha256: &str) -> Option<UpdateAsset> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let sha = sha256.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(UpdateAsset {
        url: url.to_owned(),
        sha256: sha,
    })
}

pub(crate) async fn download_and_verify<F>(
    asset: &UpdateAsset,
    dest: &Path,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("Failed to build download client: {e}"))?;
    let mut response = client
        .get(&asset.url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("Failed to download update: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Update download failed with status: {}",
            response.status()
        ));
    }
    let total = response.content_length();
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Failed to create update file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("Failed while downloading update: {e}"))?
    {
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Failed writing update file: {e}"))?;
        downloaded += chunk.len() as u64;
        on_progress(downloaded, total);
    }
    file.flush()
        .await
        .map_err(|e| format!("Failed flushing update file: {e}"))?;
    drop(file);

    if encode_hex(&hasher.finalize()) != asset.sha256 {
        let _ = tokio::fs::remove_file(dest).await;
        return Err("Update checksum verification failed.".into());
    }
    Ok(())
}

pub(crate) fn apply_update(kind: &InstallKind, staged: &Path) -> Result<ApplyOutcome, String> {
    match kind {
        InstallKind::WindowsSetup => {
            Command::new(staged)
                .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
                .spawn()
                .map_err(|e| format!("Failed to launch installer: {e}"))?;
            Ok(ApplyOutcome::ExitToInstall)
        }
        InstallKind::WindowsPortable => apply_windows_portable(staged),
        InstallKind::LinuxAppImage(target) => apply_linux_appimage(staged, target),
        InstallKind::MacosDmg => {
            Command::new("open")
                .arg(staged)
                .spawn()
                .map_err(|e| format!("Failed to open disk image: {e}"))?;
            Ok(ApplyOutcome::OpenedInstaller)
        }
        InstallKind::ExternalManaged => Err("In-app updates are managed externally.".into()),
    }
}

fn apply_windows_portable(zip_path: &Path) -> Result<ApplyOutcome, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate executable: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "Cannot locate install directory.".to_owned())?;
    let pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("stremio-lightning-update-{pid}.cmd"));
    let script = format!(
        "@echo off\r\n:wait\r\ntasklist /FI \"PID eq {pid}\" 2>NUL | find \"{pid}\" >NUL\r\n\
         if not errorlevel 1 (timeout /t 1 /nobreak >NUL & goto wait)\r\n\
         powershell -NoProfile -ExecutionPolicy Bypass -Command \"Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force\"\r\n\
         start \"\" \"{}\"\r\ndel /f /q \"{}\" >NUL 2>&1\r\ndel /f /q \"%~f0\" >NUL 2>&1\r\n",
        zip_path.display(),
        dir.display(),
        exe.display(),
        zip_path.display()
    );
    std::fs::write(&script_path, script)
        .map_err(|e| format!("Failed to write update helper: {e}"))?;
    Command::new("cmd")
        .args(["/C", "start", "", "/B"])
        .arg(&script_path)
        .spawn()
        .map_err(|e| format!("Failed to launch update helper: {e}"))?;
    Ok(ApplyOutcome::ExitToInstall)
}

#[cfg(unix)]
fn apply_linux_appimage(staged: &Path, target: &Path) -> Result<ApplyOutcome, String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Failed to mark AppImage executable: {e}"))?;
    std::fs::rename(staged, target).map_err(|e| format!("Failed to replace AppImage: {e}"))?;
    Command::new(target)
        .spawn()
        .map_err(|e| format!("Failed to relaunch AppImage: {e}"))?;
    Ok(ApplyOutcome::ExitToInstall)
}

#[cfg(not(unix))]
fn apply_linux_appimage(_staged: &Path, _target: &Path) -> Result<ApplyOutcome, String> {
    Err("AppImage updates are only supported on Linux.".into())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_bytes(payload: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(payload).await;
            }
        });
        format!("http://{addr}/asset.bin")
    }

    #[test]
    fn validates_asset_url_and_sha256() {
        let valid_sha = "a".repeat(64);
        assert!(validate_asset("https://example.com/a.exe", &valid_sha).is_some());
        assert!(validate_asset("file:///etc/passwd", &valid_sha).is_none());
        assert!(validate_asset("https://example.com/a.exe", "short").is_none());
        assert!(validate_asset("https://example.com/a.exe", &"z".repeat(64)).is_none());
    }

    #[tokio::test]
    async fn download_and_verify_accepts_matching_hash_and_rejects_mismatch() {
        let payload = b"stremio-lightning-test-binary";
        let expected_sha = encode_hex(&Sha256::digest(payload));
        let pid = std::process::id();
        let ok_path = std::env::temp_dir().join(format!("sl-upd-ok-{pid}.bin"));
        let bad_path = std::env::temp_dir().join(format!("sl-upd-bad-{pid}.bin"));

        let ok_url = serve_bytes(payload).await;
        let mut seen = 0u64;
        let ok_asset = UpdateAsset {
            url: ok_url,
            sha256: expected_sha,
        };
        download_and_verify(&ok_asset, &ok_path, |done, _| seen = done)
            .await
            .unwrap();
        assert_eq!(seen, payload.len() as u64);
        assert_eq!(std::fs::read(&ok_path).unwrap(), payload);
        let _ = std::fs::remove_file(&ok_path);

        let bad_url = serve_bytes(payload).await;
        let bad_asset = UpdateAsset {
            url: bad_url,
            sha256: "0".repeat(64),
        };
        let err = download_and_verify(&bad_asset, &bad_path, |_, _| {})
            .await
            .unwrap_err();
        assert!(err.contains("checksum"));
        assert!(!bad_path.exists());
    }
}
