// SPDX-License-Identifier: GPL-3.0-only
//! GitHub Releases auto-updater for iCast.
//!
//! Workflow:
//! 1. Query `https://api.github.com/repos/<owner>/<repo>/releases/latest`.
//! 2. Compare SemVer (`latest > current`), skipping drafts and prereleases.
//! 3. Locate `iCast-<ver>-win-x64.zip` and its companion `.sha256` (or `SHA256SUMS.txt`).
//! 4. Download via Windows WinHTTP (automatic system proxy), enforce SHA-256 verification,
//!    and extract safely with Zip-Slip protection into `%LOCALAPPDATA%\iCast\updates\staging\<ver>\payload`.
//! 5. Persist `pending.json` so the user can choose either immediate restart or
//!    automatic application on the next launch.

pub mod apply;
pub mod winhttp;

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

use icast_protocol::{UpdateStage, UpdateStatus};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

pub type Result<T> = std::result::Result<T, UpdateError>;

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("更新仓库地址无效（应为 owner/repo）: {0}")]
    InvalidRepo(String),
    #[error("不允许的下载地址: {0}")]
    UntrustedUrl(String),
    #[error("网络请求失败: {0}")]
    Http(String),
    #[error("GitHub 返回状态码 {0}")]
    HttpStatus(u32),
    #[error("解析版本或发布信息失败: {0}")]
    Parse(String),
    #[error("缺少匹配的 Windows x64 更新包或 SHA-256 校验文件")]
    MissingAsset,
    #[error("更新包 SHA-256 校验失败（期望 {expected}，实际 {actual}）")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("更新包结构无效: {0}")]
    InvalidArchive(String),
    #[error("下载已取消")]
    Cancelled,
    #[error("文件读写失败: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        if trimmed.contains('-') || trimmed.contains('+') {
            return None;
        }
        let mut parts = trimmed.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

pub fn validate_repo(repo: &str) -> Result<String> {
    let trimmed = repo.trim().trim_matches('/');
    let Some((owner, name)) = trimmed.split_once('/') else {
        return Err(UpdateError::InvalidRepo(repo.to_string()));
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && !s.contains("..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !valid_part(owner) || !valid_part(name) || name.contains('/') {
        return Err(UpdateError::InvalidRepo(repo.to_string()));
    }
    Ok(format!("{owner}/{name}"))
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUpdate {
    pub version: String,
    pub install_dir: String,
    pub payload_dir: String,
    pub sha256: String,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
    pub apply_on_restart: bool,
    #[serde(default)]
    pub attempts: u32,
}

pub struct UpdatePaths {
    pub root: PathBuf,
    pub staging_root: PathBuf,
    pub apply_root: PathBuf,
    pub pending_file: PathBuf,
}

impl UpdatePaths {
    pub fn from_root(root: PathBuf) -> Self {
        let staging_root = root.join("staging");
        let apply_root = root.join("apply");
        let pending_file = root.join("pending.json");
        Self {
            root,
            staging_root,
            apply_root,
            pending_file,
        }
    }

    pub fn default_user_paths() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Self::from_root(base.join("iCast").join("updates"))
    }
}

pub trait UpdateTransport {
    fn get_text(&self, url: &str, accept: &str) -> Result<String>;
    fn download_file(
        &self,
        url: &str,
        destination: &Path,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<String>;
}

pub struct WinHttpTransport {
    user_agent: String,
}

impl WinHttpTransport {
    pub fn new(current_version: &str) -> Self {
        Self {
            user_agent: format!("iCast/{current_version}"),
        }
    }
}

impl UpdateTransport for WinHttpTransport {
    fn get_text(&self, url: &str, accept: &str) -> Result<String> {
        winhttp::get_text(url, &self.user_agent, accept)
    }

    fn download_file(
        &self,
        url: &str,
        destination: &Path,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<String> {
        winhttp::download_file(url, &self.user_agent, destination, cancel, on_progress)
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseCandidate {
    pub version: String,
    pub release_url: String,
    pub release_notes: Option<String>,
    pub zip_name: String,
    pub zip_url: String,
    pub zip_size: u64,
    pub sha_url: String,
}

pub fn load_pending(paths: &UpdatePaths) -> Option<PendingUpdate> {
    let text = fs::read_to_string(&paths.pending_file).ok()?;
    let pending: PendingUpdate = serde_json::from_str(&text).ok()?;
    let payload = Path::new(&pending.payload_dir);
    if !payload.join("iCast.exe").is_file()
        || !payload
            .join("resources")
            .join("kernel")
            .join("icast-core.exe")
            .is_file()
    {
        return None;
    }
    Some(pending)
}

pub fn save_pending(paths: &UpdatePaths, pending: &PendingUpdate) -> Result<()> {
    fs::create_dir_all(&paths.root)?;
    let tmp = paths.root.join("pending.json.tmp");
    let json = serde_json::to_string_pretty(pending)
        .map_err(|e| UpdateError::Parse(e.to_string()))?;
    fs::write(&tmp, json)?;
    if paths.pending_file.exists() {
        let _ = fs::remove_file(&paths.pending_file);
    }
    fs::rename(&tmp, &paths.pending_file)?;
    Ok(())
}

pub fn clear_pending(paths: &UpdatePaths) {
    if let Some(pending) = load_pending(paths) {
        let payload = PathBuf::from(&pending.payload_dir);
        if let Some(ver_dir) = payload.parent() {
            let _ = fs::remove_dir_all(ver_dir);
        }
    }
    let _ = fs::remove_file(&paths.pending_file);
}

pub fn set_apply_on_restart(paths: &UpdatePaths, enable: bool) -> Result<Option<PendingUpdate>> {
    let Some(mut pending) = load_pending(paths) else {
        return Ok(None);
    };
    pending.apply_on_restart = enable;
    save_pending(paths, &pending)?;
    Ok(Some(pending))
}

pub fn status_from_pending(
    current_version: &str,
    repo: &str,
    pending: &PendingUpdate,
) -> UpdateStatus {
    UpdateStatus {
        stage: if pending.apply_on_restart {
            UpdateStage::Deferred
        } else {
            UpdateStage::Ready
        },
        current_version: current_version.to_string(),
        latest_version: Some(pending.version.clone()),
        release_url: pending.release_url.clone(),
        release_notes: pending.release_notes.clone(),
        downloaded_bytes: 0,
        total_bytes: 0,
        apply_on_restart: pending.apply_on_restart,
        repo: repo.to_string(),
        message: Some(if pending.apply_on_restart {
            format!("v{} 已就绪，将在下次重启时自动完成更新", pending.version)
        } else {
            format!("v{} 已下载并校验完成", pending.version)
        }),
    }
}

pub fn check_latest_release(
    transport: &dyn UpdateTransport,
    repo: &str,
    current_version: &str,
) -> Result<Option<ReleaseCandidate>> {
    let clean_repo = validate_repo(repo)?;
    let current = SemVer::parse(current_version)
        .ok_or_else(|| UpdateError::Parse(format!("当前版本号无效: {current_version}")))?;
    let api_url = format!("https://api.github.com/repos/{clean_repo}/releases/latest");
    let body = transport.get_text(&api_url, "application/vnd.github+json")?;
    let release: GitHubRelease =
        serde_json::from_str(&body).map_err(|e| UpdateError::Parse(e.to_string()))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let Some(latest) = SemVer::parse(&release.tag_name) else {
        return Ok(None);
    };
    if latest <= current {
        return Ok(None);
    }
    let version = format!("{}.{}.{}", latest.major, latest.minor, latest.patch);
    let expected_zip = format!("iCast-{version}-win-x64.zip");
    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&expected_zip))
        .or_else(|| {
            release.assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.starts_with("icast-") && lower.ends_with("-win-x64.zip")
            })
        })
        .ok_or(UpdateError::MissingAsset)?;

    let companion_sha = format!("{}.sha256", zip_asset.name);
    let sha_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&companion_sha))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        })
        .ok_or(UpdateError::MissingAsset)?;

    Ok(Some(ReleaseCandidate {
        version,
        release_url: release.html_url,
        release_notes: release.body.map(|b| truncate_notes(&b, 600)),
        zip_name: zip_asset.name.clone(),
        zip_url: zip_asset.browser_download_url.clone(),
        zip_size: zip_asset.size,
        sha_url: sha_asset.browser_download_url.clone(),
    }))
}

pub fn parse_sha256_manifest(content: &str, expected_filename: &str) -> Result<String> {
    let target = expected_filename.to_ascii_lowercase();
    let mut fallback: Option<String> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let hash_lower = hash.to_ascii_lowercase();
        match parts.next() {
            Some(file_part) => {
                let clean = file_part.trim_start_matches('*');
                let base = Path::new(clean)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(clean)
                    .to_ascii_lowercase();
                if base == target {
                    return Ok(hash_lower);
                }
            }
            None => {
                if fallback.is_none() {
                    fallback = Some(hash_lower);
                }
            }
        }
    }
    fallback.ok_or_else(|| UpdateError::Parse("校验文件中未找到匹配的 SHA-256 哈希".to_string()))
}

pub fn stage_release(
    transport: &dyn UpdateTransport,
    paths: &UpdatePaths,
    install_dir: &Path,
    candidate: &ReleaseCandidate,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<PendingUpdate> {
    let sha_text = transport.get_text(&candidate.sha_url, "text/plain")?;
    let expected_sha = parse_sha256_manifest(&sha_text, &candidate.zip_name)?;

    let ver_dir = paths.staging_root.join(&candidate.version);
    if ver_dir.exists() {
        let _ = fs::remove_dir_all(&ver_dir);
    }
    fs::create_dir_all(&ver_dir)?;

    let zip_path = ver_dir.join(&candidate.zip_name);
    let actual_sha = transport.download_file(&candidate.zip_url, &zip_path, cancel, on_progress)?;
    if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
        let _ = fs::remove_dir_all(&ver_dir);
        return Err(UpdateError::ChecksumMismatch {
            expected: expected_sha,
            actual: actual_sha,
        });
    }

    let payload_dir = ver_dir.join("payload");
    extract_portable_zip(&zip_path, &payload_dir)?;
    let _ = fs::remove_file(&zip_path);

    if !payload_dir.join("iCast.exe").is_file()
        || !payload_dir
            .join("resources")
            .join("kernel")
            .join("icast-core.exe")
            .is_file()
    {
        let _ = fs::remove_dir_all(&ver_dir);
        return Err(UpdateError::InvalidArchive(
            "更新包缺少 iCast.exe 或 icast-core.exe".to_string(),
        ));
    }

    let pending = PendingUpdate {
        version: candidate.version.clone(),
        install_dir: install_dir.to_string_lossy().to_string(),
        payload_dir: payload_dir.to_string_lossy().to_string(),
        sha256: actual_sha,
        release_url: if candidate.release_url.is_empty() {
            None
        } else {
            Some(candidate.release_url.clone())
        },
        release_notes: candidate.release_notes.clone(),
        apply_on_restart: true,
        attempts: 0,
    };
    save_pending(paths, &pending)?;
    Ok(pending)
}

pub fn extract_portable_zip(zip_path: &Path, destination: &Path) -> Result<()> {
    let file = File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| UpdateError::InvalidArchive(e.to_string()))?;

    // Detect whether all archive entries live under a single top-level folder (e.g. `iCast/`).
    let mut single_root: Option<String> = None;
    let mut has_common_root = true;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| UpdateError::InvalidArchive(e.to_string()))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(UpdateError::InvalidArchive(format!(
                "检测到非法压缩路径: {}",
                entry.name()
            )));
        };
        let mut comps = rel.components();
        match comps.next() {
            Some(Component::Normal(first)) => {
                let first_str = first.to_string_lossy().to_string();
                match &single_root {
                    None => single_root = Some(first_str),
                    Some(existing) if existing.eq_ignore_ascii_case(&first_str) => {}
                    _ => {
                        has_common_root = false;
                        break;
                    }
                }
            }
            _ => {
                has_common_root = false;
                break;
            }
        }
    }

    fs::create_dir_all(destination)?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| UpdateError::InvalidArchive(e.to_string()))?;
        let Some(enclosed) = entry.enclosed_name() else {
            return Err(UpdateError::InvalidArchive(format!(
                "检测到非法压缩路径: {}",
                entry.name()
            )));
        };
        let rel = if has_common_root && single_root.is_some() {
            let mut comps = enclosed.components();
            let _ = comps.next();
            comps.as_path().to_path_buf()
        } else {
            enclosed
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = destination.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

/// Checks if a pending update should be applied right now during startup before
/// loading UI or kernel DLLs. Returns `Ok(true)` if the detached updater worker
/// was launched and the caller should exit immediately.
pub fn maybe_launch_pending_on_startup(
    paths: &UpdatePaths,
    install_dir: &Path,
    current_version: &str,
) -> Result<bool> {
    let Some(mut pending) = load_pending(paths) else {
        return Ok(false);
    };
    if !pending.apply_on_restart {
        return Ok(false);
    }
    let same_dir = Path::new(&pending.install_dir)
        .to_string_lossy()
        .eq_ignore_ascii_case(&install_dir.to_string_lossy());
    if !same_dir {
        return Ok(false);
    }
    let cur = SemVer::parse(current_version);
    let target = SemVer::parse(&pending.version);
    if cur.is_some() && target.is_some() && target <= cur {
        clear_pending(paths);
        return Ok(false);
    }
    if pending.attempts >= 2 {
        clear_pending(paths);
        return Ok(false);
    }
    pending.attempts += 1;
    save_pending(paths, &pending)?;
    launch_detached_updater(paths, &pending, true)?;
    Ok(true)
}

/// Copies the lightweight `icast-recovery.exe` worker outside the install
/// directory so it holds zero file locks on `install_dir`, then starts it in
/// `--apply-update` mode.
pub fn launch_detached_updater(
    paths: &UpdatePaths,
    pending: &PendingUpdate,
    relaunch: bool,
) -> Result<()> {
    let install_dir = Path::new(&pending.install_dir);
    let payload_dir = Path::new(&pending.payload_dir);
    let source_worker = [
        payload_dir
            .join("resources")
            .join("kernel")
            .join("icast-recovery.exe"),
        install_dir
            .join("resources")
            .join("kernel")
            .join("icast-recovery.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .ok_or_else(|| UpdateError::InvalidArchive("缺少更新执行组件 icast-recovery.exe".to_string()))?;

    fs::create_dir_all(&paths.apply_root)?;
    let temp_worker = paths
        .apply_root
        .join(format!("icast-updater-{}.exe", std::process::id()));
    fs::copy(&source_worker, &temp_worker)?;

    let relaunch_target = if relaunch {
        install_dir.join("iCast.exe").to_string_lossy().to_string()
    } else {
        String::new()
    };

    let mut cmd = std::process::Command::new(&temp_worker);
    cmd.arg("--apply-update")
        .arg(std::process::id().to_string())
        .arg(&pending.install_dir)
        .arg(&pending.payload_dir)
        .arg(&paths.pending_file)
        .arg(relaunch_target)
        .current_dir(&paths.apply_root);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    cmd.spawn()?;
    Ok(())
}

fn truncate_notes(notes: &str, max_chars: usize) -> String {
    let trimmed = notes.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    struct MockTransport {
        texts: HashMap<String, String>,
        binaries: HashMap<String, Vec<u8>>,
    }

    impl UpdateTransport for MockTransport {
        fn get_text(&self, url: &str, _accept: &str) -> Result<String> {
            self.texts
                .get(url)
                .cloned()
                .ok_or(UpdateError::HttpStatus(404))
        }

        fn download_file(
            &self,
            url: &str,
            destination: &Path,
            _cancel: &AtomicBool,
            on_progress: &mut dyn FnMut(u64, u64),
        ) -> Result<String> {
            let data = self
                .binaries
                .get(url)
                .ok_or(UpdateError::HttpStatus(404))?;
            if let Some(p) = destination.parent() {
                fs::create_dir_all(p)?;
            }
            fs::write(destination, data)?;
            on_progress(data.len() as u64, data.len() as u64);
            Ok(hex::encode(Sha256::digest(data)))
        }
    }

    fn make_mock_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            for (name, data) in entries {
                writer.start_file(*name, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn unique_temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "icast-updater-test-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn semver_and_repo_validation() {
        assert!(SemVer::parse("v1.2.0") > SemVer::parse("1.1.9"));
        assert!(SemVer::parse("1.2.0-beta.1").is_none());
        assert_eq!(validate_repo("acme/iCast").unwrap(), "acme/iCast");
        assert!(validate_repo("https://github.com/acme/iCast").is_err());
        assert!(validate_repo("../evil").is_err());
        assert!(winhttp::validate_github_https_url("https://api.github.com/repos/a/b").is_ok());
        assert!(winhttp::validate_github_https_url("http://github.com/a/b").is_err());
        assert!(winhttp::validate_github_https_url("https://evil.example/a.zip").is_err());
    }

    #[test]
    fn stage_verifies_sha256_and_rejects_mismatch() {
        let root = unique_temp("stage");
        let paths = UpdatePaths::from_root(root.join("updates"));
        let install_dir = root.join("install");
        fs::create_dir_all(&install_dir).unwrap();

        let zip_bytes = make_mock_zip(&[
            ("iCast/iCast.exe", b"new-ui-binary"),
            ("iCast/resources/kernel/icast-core.exe", b"new-core-binary"),
            ("iCast/README.md", b"v1.1.0"),
        ]);
        let good_sha = hex::encode(Sha256::digest(&zip_bytes));

        let api_url = "https://api.github.com/repos/demo/iCast/releases/latest".to_string();
        let zip_url = "https://github.com/demo/iCast/releases/download/v1.1.0/iCast-1.1.0-win-x64.zip".to_string();
        let sha_url = format!("{zip_url}.sha256");

        let release_json = serde_json::json!({
            "tag_name": "v1.1.0",
            "html_url": "https://github.com/demo/iCast/releases/tag/v1.1.0",
            "body": "Bug fixes and improvements",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "iCast-1.1.0-win-x64.zip", "browser_download_url": zip_url, "size": zip_bytes.len() },
                { "name": "iCast-1.1.0-win-x64.zip.sha256", "browser_download_url": sha_url, "size": 90 }
            ]
        }).to_string();

        // Bad SHA-256 must fail and leave no pending.json
        let mut bad_texts = HashMap::new();
        bad_texts.insert(api_url.clone(), release_json.clone());
        bad_texts.insert(sha_url.clone(), format!("{}  iCast-1.1.0-win-x64.zip\n", "0".repeat(64)));
        let mut binaries = HashMap::new();
        binaries.insert(zip_url.clone(), zip_bytes.clone());
        let bad_transport = MockTransport { texts: bad_texts, binaries: binaries.clone() };

        let candidate = check_latest_release(&bad_transport, "demo/iCast", "1.0.0").unwrap().unwrap();
        let cancel = AtomicBool::new(false);
        let err = stage_release(&bad_transport, &paths, &install_dir, &candidate, &cancel, &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        assert!(load_pending(&paths).is_none());

        // Good SHA-256 succeeds and creates pending.json
        let mut good_texts = HashMap::new();
        good_texts.insert(api_url, release_json);
        good_texts.insert(sha_url, format!("{good_sha}  iCast-1.1.0-win-x64.zip\n"));
        let good_transport = MockTransport { texts: good_texts, binaries };

        let mut progress_seen = false;
        let pending = stage_release(&good_transport, &paths, &install_dir, &candidate, &cancel, &mut |d, t| {
            if d > 0 && t >= d { progress_seen = true; }
        }).unwrap();
        assert!(progress_seen);
        assert_eq!(pending.version, "1.1.0");
        assert!(pending.apply_on_restart);
        assert!(load_pending(&paths).is_some());

        // Transactional apply preserves user settings and logs while updating binaries
        fs::create_dir_all(install_dir.join("resources").join("kernel").join("logs")).unwrap();
        fs::write(install_dir.join("iCast.exe"), b"old-ui").unwrap();
        fs::write(install_dir.join("resources").join("kernel").join("settings.json"), b"{\"volume\":88}").unwrap();
        fs::write(install_dir.join("resources").join("kernel").join("logs").join("keep.log"), b"log").unwrap();

        apply::apply_payload_transaction(&install_dir, Path::new(&pending.payload_dir)).unwrap();
        assert_eq!(fs::read(install_dir.join("iCast.exe")).unwrap(), b"new-ui-binary");
        assert_eq!(
            fs::read(install_dir.join("resources").join("kernel").join("icast-core.exe")).unwrap(),
            b"new-core-binary"
        );
        assert_eq!(
            fs::read(install_dir.join("resources").join("kernel").join("settings.json")).unwrap(),
            b"{\"volume\":88}"
        );
        assert!(install_dir.join("resources").join("kernel").join("logs").join("keep.log").is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_slip_entries_are_rejected() {
        let root = unique_temp("zipslip");
        let zip_path = root.join("evil.zip");
        let bytes = make_mock_zip(&[("../escape.txt", b"bad")]);
        fs::write(&zip_path, bytes).unwrap();
        let err = extract_portable_zip(&zip_path, &root.join("out")).unwrap_err();
        assert!(matches!(err, UpdateError::InvalidArchive(_)));
        let _ = fs::remove_dir_all(&root);
    }
}
