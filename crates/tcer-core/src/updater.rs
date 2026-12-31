//! Opt-in GitHub Release update checker and atomic in-app self-updater
//! (`core/update_check.py` + `core/updater.py` port).
//!
//! Update checking silently degrades to `None` / `false` on any network or parse failure so
//! background checks never surface transient errors to the workbench UI.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VERSION;

pub const GITHUB_REPO: &str = "vexel-tech/TCER";
const CHECK_TIMEOUT_SECS: u64 = 8;
const DOWNLOAD_CONNECT_TIMEOUT_SECS: u64 = 20;
const DOWNLOAD_TIMEOUT_SECS: u64 = 600;

static HEADING_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(#{1,6})\s+(.*)$").expect("valid HEADING_RE"));
static BULLET_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*[-*+]\s+(.*)$").expect("valid BULLET_RE"));
static CODE_SPAN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"`([^`]+)`").expect("valid CODE_SPAN_RE"));
static BOLD_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\*\*([^*]+)\*\*").expect("valid BOLD_RE"));
static ITALIC_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\*([^*]+)\*").expect("valid ITALIC_RE"));

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: Vec<u64>,
    pub url: String,
    pub notes: String,
    pub assets: Vec<ReleaseAsset>,
}

/// Parse a version tag (`"v3.0.1-alpha.1"` -> `vec![3, 0, 1]`) into comparable integer segments.
pub fn parse_version(raw: &str) -> Vec<u64> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next().unwrap_or("").trim();
    if core.is_empty() {
        return vec![0];
    }
    let mut parts = Vec::new();
    for seg in core.split('.') {
        let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        let val = if digits.is_empty() {
            0
        } else {
            digits.parse::<u64>().unwrap_or(0)
        };
        parts.push(val);
    }
    if parts.is_empty() { vec![0] } else { parts }
}

fn pad_versions(a: &[u64], b: &[u64]) -> (Vec<u64>, Vec<u64>) {
    let n = a.len().max(b.len());
    let mut pa = a.to_vec();
    let mut pb = b.to_vec();
    pa.resize(n, 0);
    pb.resize(n, 0);
    (pa, pb)
}

fn split_prerelease(raw: &str) -> (&str, Option<&str>) {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = s.split('+').next().unwrap_or("").trim();
    match without_build.split_once('-') {
        Some((core, pre)) => (core.trim(), Some(pre.trim()).filter(|p| !p.is_empty())),
        None => (without_build, None),
    }
}

/// True if `remote_tag` is strictly newer than `local` (defaults to `tcer_core::VERSION`).
/// Follows SemVer pre-release ordering: `3.0.0` > `3.0.0-rc.1` > `3.0.0-alpha.1`.
pub fn is_newer(remote_tag: &str, local: Option<&str>) -> bool {
    let local_s = local.unwrap_or(VERSION);
    let r = parse_version(remote_tag);
    let c = parse_version(local_s);
    let (rp, cp) = pad_versions(&r, &c);
    if rp != cp {
        return rp > cp;
    }
    let (_, r_pre) = split_prerelease(remote_tag);
    let (_, c_pre) = split_prerelease(local_s);
    match (r_pre, c_pre) {
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(ra), Some(ca)) => ra > ca,
        (None, None) => false,
    }
}

/// Query GitHub's latest release metadata. Any network/HTTP/JSON error returns `None`.
pub fn latest_release() -> Option<ReleaseInfo> {
    let api_url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    latest_release_from_url(&api_url)
}

pub fn latest_release_from_url(api_url: &str) -> Option<ReleaseInfo> {
    let client = Client::builder()
        .timeout(Duration::from_secs(CHECK_TIMEOUT_SECS))
        .build()
        .ok()?;
    let resp = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", format!("TCER/{VERSION}"))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data: Value = resp.json().ok()?;
    let obj = data.as_object()?;
    let tag = obj.get("tag_name")?.as_str()?.trim().to_string();
    if tag.is_empty() {
        return None;
    }
    let url = obj
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let notes = obj
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut assets = Vec::new();
    if let Some(arr) = obj.get("assets").and_then(|v| v.as_array()) {
        for a in arr {
            let name = a
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let download_url = a
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let size = a.get("size").and_then(|v| v.as_u64());
            assets.push(ReleaseAsset {
                name,
                download_url,
                size,
            });
        }
    }
    Some(ReleaseInfo {
        version: parse_version(&tag),
        tag,
        url,
        notes,
        assets,
    })
}

/// Clean GitHub release Markdown into plain readable text for compact banners/tooltips.
pub fn render_notes(md: &str) -> String {
    if md.is_empty() {
        return String::new();
    }
    let inline = |s: &str| -> String {
        let s1 = CODE_SPAN_RE.replace_all(s, "$1");
        let s2 = BOLD_RE.replace_all(&s1, "$1");
        ITALIC_RE.replace_all(&s2, "$1").into_owned()
    };

    let mut out: Vec<String> = Vec::new();
    for raw in md.lines() {
        let s = raw.trim_end();
        if s.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        if let Some(cap) = HEADING_RE.captures(s) {
            out.push(inline(cap[2].trim()));
            continue;
        }
        if let Some(cap) = BULLET_RE.captures(s) {
            out.push(format!("• {}", inline(cap[1].trim())));
            continue;
        }
        let ltrimmed = s.trim_start();
        if ltrimmed.starts_with('>') {
            out.push(inline(ltrimmed.trim_start_matches('>').trim()));
            continue;
        }
        out.push(inline(s));
    }

    let mut result: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for line in out {
        let blank = line.trim().is_empty();
        if blank && prev_blank {
            continue;
        }
        result.push(line);
        prev_blank = blank;
    }
    result.join("\n").trim().to_string()
}

// ---------------------------------------------------------------------------
// Self-update download & platform replacement (`core/updater.py` port)
// ---------------------------------------------------------------------------

pub fn current_exe() -> Result<PathBuf, String> {
    let canon = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| format!("无法解析当前可执行文件路径：{e}"))?;
    let clean = crate::parse_util::strip_windows_verbatim(&canon.to_string_lossy());
    Ok(PathBuf::from(clean))
}

fn secure_staging_dir() -> Result<PathBuf, String> {
    let dir = crate::app_dirs::prefs_dir().join("updates");
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新暂存目录失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

pub fn download_target() -> Result<PathBuf, String> {
    let exe = current_exe()?;
    if cfg!(windows) {
        let parent = exe
            .parent()
            .ok_or_else(|| "可执行文件缺少父目录".to_string())?;
        Ok(parent.join("TCER.update.exe"))
    } else if cfg!(target_os = "macos") {
        Ok(secure_staging_dir()?.join("TCER.update.zip"))
    } else {
        Ok(secure_staging_dir()?.join("TCER.update.AppImage"))
    }
}

/// Select the matching release asset for the current OS & CPU architecture.
pub fn asset_for_current_platform(release: &ReleaseInfo) -> Option<ReleaseAsset> {
    asset_for_platform(release, std::env::consts::OS, std::env::consts::ARCH)
}

pub fn asset_for_platform(release: &ReleaseInfo, os: &str, arch: &str) -> Option<ReleaseAsset> {
    for asset in &release.assets {
        let low = asset.name.to_lowercase();
        if low.contains("server")
            || low.ends_with(".sha256")
            || low.ends_with(".sig")
            || low.ends_with(".tar.gz")
            || low.ends_with(".tgz")
        {
            continue;
        }
        match os {
            "windows" => {
                if low.ends_with(".exe") && !low.contains("setup") {
                    return Some(asset.clone());
                }
            }
            "macos" => {
                let arch_ok = if arch == "aarch64" {
                    low.contains("arm64") || low.contains("aarch64")
                } else {
                    low.contains("x64") || low.contains("x86_64")
                };
                if (low.contains("macos") || low.contains("darwin") || low.ends_with(".app.zip"))
                    && arch_ok
                    && low.ends_with(".zip")
                {
                    return Some(asset.clone());
                }
            }
            "linux" => {
                let arch_ok = if arch == "aarch64" {
                    low.contains("arm64") || low.contains("aarch64")
                } else {
                    low.contains("x64") || low.contains("x86_64") || !low.contains("arm64")
                };
                if arch_ok
                    && (low.ends_with(".appimage")
                        || (low.starts_with("tcer-linux-")
                            && !low.ends_with(".deb")
                            && !low.ends_with(".rpm")
                            && !low.ends_with(".zip")))
                {
                    return Some(asset.clone());
                }
            }
            _ => {}
        }
    }
    // Fallback for Windows installer `.exe` if portable `.exe` wasn't matched first
    if os == "windows" {
        for asset in &release.assets {
            let low = asset.name.to_lowercase();
            if low.ends_with(".exe") && !low.contains("server") {
                return Some(asset.clone());
            }
        }
    }
    None
}

fn verify_update_payload_magic(path: &Path) -> Result<(), String> {
    let mut fh = File::open(path).map_err(|e| format!("打开更新包失败：{e}"))?;
    let mut magic = [0u8; 4];
    let n = fh
        .read(&mut magic)
        .map_err(|e| format!("读取更新包文件头失败：{e}"))?;
    if n < 4 {
        return Err("更新包体积异常（小于 4 字节）".to_string());
    }
    if magic[0] == 0x1f && magic[1] == 0x8b {
        return Err("拒绝将未解压的 gzip 归档直接覆盖可执行文件".to_string());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let ok = if ext == "zip" {
        magic == [b'P', b'K', 0x03, 0x04]
    } else if cfg!(windows) || ext == "exe" {
        magic[0] == b'M' && magic[1] == b'Z'
    } else if cfg!(target_os = "macos") {
        matches!(
            magic,
            [0xfe, 0xed, 0xfa, 0xce]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        )
    } else {
        magic == [0x7f, b'E', b'L', b'F']
    };
    if !ok {
        return Err("更新包可执行文件头签名校验未通过".to_string());
    }
    Ok(())
}

/// Stream-download `url` to `dest` via exclusive `dest.<pid>.part`, verifying `Content-Length` & magic bytes before atomic rename.
pub fn download<F>(url: &str, dest: &Path, mut progress_cb: Option<F>) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    let part = dest.with_file_name(format!(
        "{}.{}.part",
        dest.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "TCER.update".to_string()),
        std::process::id()
    ));

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(DOWNLOAD_CONNECT_TIMEOUT_SECS))
        .tcp_keepalive(Duration::from_secs(30))
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))?;

    let mut resp = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0 (compatible; TCER-Updater)")
        .header("Accept", "application/octet-stream")
        .send()
        .map_err(|e| format!("下载请求失败：{e}"))?;

    if !resp.status().is_success() {
        return Err(format!("下载失败：HTTP {}", resp.status().as_u16()));
    }

    let total = resp.content_length();
    let result = (|| -> Result<(), String> {
        if let Some(parent) = part.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建下载目录失败：{e}"))?;
        }
        let _ = fs::remove_file(&part);
        let mut fh = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|e| format!("创建临时下载文件失败：{e}"))?;
        let mut buf = [0u8; 32 * 1024];
        let mut done = 0u64;
        loop {
            let n = resp
                .read(&mut buf)
                .map_err(|e| format!("读取下载数据流失败：{e}"))?;
            if n == 0 {
                break;
            }
            fh.write_all(&buf[..n])
                .map_err(|e| format!("写入下载文件失败：{e}"))?;
            done += n as u64;
            if let Some(cb) = progress_cb.as_mut() {
                cb(done, total);
            }
        }
        fh.flush().map_err(|e| format!("刷新下载缓冲失败：{e}"))?;
        drop(fh);

        if let Some(expected) = total {
            if done != expected {
                return Err(format!("下载不完整：{done}/{expected} 字节"));
            }
        }
        if done == 0 {
            return Err("下载内容为空".to_string());
        }
        let _ = fs::remove_file(dest);
        fs::rename(&part, dest).map_err(|e| format!("原子替换下载包失败：{e}"))?;
        verify_update_payload_magic(dest)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Replace the running executable with `new_binary` and spawn the updated instance.
/// The caller must exit the current process immediately after `Ok(())`.
pub fn apply_and_restart(new_binary: &Path) -> Result<(), String> {
    if !new_binary.is_file() {
        return Err(format!("更新文件不存在：{}", new_binary.display()));
    }
    verify_update_payload_magic(new_binary)?;
    let exe = current_exe()?;
    let exe_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if exe_name.contains("cargo") || exe_name.starts_with("tcer_core-") {
        return Err("开发/测试构建环境不支持覆盖自身可执行文件".to_string());
    }

    if cfg!(windows) {
        windows_replace(&exe, new_binary)
    } else if cfg!(target_os = "macos") {
        mac_replace(&exe, new_binary)
    } else if cfg!(target_os = "linux") {
        linux_replace(&exe, new_binary)
    } else {
        Err(format!(
            "当前系统不支持应用内直接更新：{}",
            std::env::consts::OS
        ))
    }
}

pub fn build_windows_updater_bat(exe: &Path, new_binary: &Path) -> String {
    build_windows_updater_bat_with_launch(
        exe,
        new_binary,
        r#"if exist "%EXE%" start "" /D "%DIR%" "%EXE%""#,
    )
}

fn build_windows_updater_bat_with_launch(
    exe: &Path,
    new_binary: &Path,
    launch_line: &str,
) -> String {
    let exe_clean = crate::parse_util::strip_windows_verbatim(&exe.to_string_lossy());
    let dir_clean = exe
        .parent()
        .map(|p| crate::parse_util::strip_windows_verbatim(&p.to_string_lossy()))
        .unwrap_or_default();
    let new_clean = crate::parse_util::strip_windows_verbatim(&new_binary.to_string_lossy());
    let exe_s = exe_clean.replace('%', "%%");
    let dir_s = dir_clean.replace('%', "%%");
    let new_s = new_clean.replace('%', "%%");
    format!(
        "@echo off\r\n\
         setlocal DisableDelayedExpansion\r\n\
         chcp 65001 >nul 2>nul\r\n\
         set \"EXE={exe_s}\"\r\n\
         set \"DIR={dir_s}\"\r\n\
         set \"NEW={new_s}\"\r\n\
         set /A TRIES=0\r\n\
         :wait\r\n\
         move /Y \"%NEW%\" \"%EXE%\" >nul 2>nul\r\n\
         if not exist \"%NEW%\" goto launched\r\n\
         set /A TRIES+=1\r\n\
         if %TRIES% GEQ 60 goto done\r\n\
         ping -n 2 127.0.0.1 >nul\r\n\
         goto wait\r\n\
         :launched\r\n\
         {launch_line}\r\n\
         :done\r\n\
         del \"%~f0\" >nul 2>nul\r\n"
    )
}

fn spawn_windows_updater_bat(bat: &Path) -> Result<(), String> {
    let bat_clean = crate::parse_util::strip_windows_verbatim(&bat.to_string_lossy());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let comspec = std::env::var("COMSPEC")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "cmd.exe".to_string());
        let mut c = Command::new(comspec);
        c.raw_arg(format!("/d /v:off /s /c \"\"{bat_clean}\"\""));
        c.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 Windows 更新脚本失败：{e}"))?;
    }
    #[cfg(not(windows))]
    {
        Command::new("cmd")
            .args(["/d", "/v:off", "/c", &bat_clean])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 Windows 更新脚本失败：{e}"))?;
    }
    Ok(())
}

fn windows_replace(exe: &Path, new_binary: &Path) -> Result<(), String> {
    let parent = exe
        .parent()
        .ok_or_else(|| "可执行文件缺少父目录".to_string())?;
    let bat = parent.join("_tcer_updater.bat");
    let script = build_windows_updater_bat(exe, new_binary);
    fs::write(&bat, script.as_bytes()).map_err(|e| format!("写入更新脚本失败：{e}"))?;
    spawn_windows_updater_bat(&bat)
}

fn mac_replace(exe: &Path, new_archive: &Path) -> Result<(), String> {
    let in_bundle = exe.parent().and_then(|p| p.file_name()) == Some("MacOS".as_ref())
        && exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.file_name())
            == Some("Contents".as_ref());

    if in_bundle && new_archive.extension().and_then(|e| e.to_str()) == Some("zip") {
        let app_bundle = exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .ok_or_else(|| "无法定位 macOS .app bundle 目录".to_string())?;
        let extract_dir = secure_staging_dir()?.join(format!(
            "tcer_mac_update_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&extract_dir);
        fs::create_dir_all(&extract_dir).map_err(|e| format!("创建解压目录失败：{e}"))?;

        let status = Command::new("ditto")
            .args([
                "-x",
                "-k",
                &new_archive.to_string_lossy(),
                &extract_dir.to_string_lossy(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("执行 ditto 解压失败：{e}"))?;
        if !status.success() {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err("解压 macOS .app.zip 失败".to_string());
        }

        let new_app = fs::read_dir(&extract_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|x| x.to_str()) == Some("app"));
        let Some(new_app) = new_app else {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err("mac .app.zip 解压后未找到 .app bundle".to_string());
        };

        let old = app_bundle.with_file_name(format!(
            "{}.old",
            app_bundle
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "TCER.app".to_string())
        ));
        if old.exists() {
            let _ = fs::remove_dir_all(&old);
        }
        if app_bundle.exists() {
            fs::rename(app_bundle, &old).map_err(|e| format!("备份旧 .app 失败：{e}"))?;
        }
        fs::rename(&new_app, app_bundle).map_err(|e| format!("替换新 .app 失败：{e}"))?;
        let _ = fs::remove_dir_all(&extract_dir);
        let _ = fs::remove_file(new_archive);

        let _ = Command::new("xattr")
            .args(["-dr", "com.apple.quarantine", &app_bundle.to_string_lossy()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        Command::new("open")
            .args(["-n", &app_bundle.to_string_lossy()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动新 .app 失败：{e}"))?;
        return Ok(());
    }

    if new_archive.extension().and_then(|e| e.to_str()) == Some("zip") {
        return Err("非 .app bundle 运行模式无法直接套用 .zip 更新包".to_string());
    }

    let tmp_target = exe.with_extension("new_bin");
    fs::copy(new_archive, &tmp_target).map_err(|e| format!("复制可执行文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_target, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&tmp_target, exe).map_err(|e| format!("原子覆盖可执行文件失败：{e}"))?;
    let _ = Command::new("xattr")
        .args(["-d", "com.apple.quarantine", &exe.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("重启新版本失败：{e}"))?;
    Ok(())
}

fn linux_replace(exe: &Path, new_binary: &Path) -> Result<(), String> {
    let target = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| exe.to_path_buf());
    let tmp_target = target.with_extension("new_bin");
    fs::copy(new_binary, &tmp_target).map_err(|e| format!("复制更新包失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_target, fs::Permissions::from_mode(0o755));
    }
    fs::rename(&tmp_target, &target).map_err(|e| format!("替换 Linux 可执行文件失败：{e}"))?;
    Command::new(&target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动新版本失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_version_and_is_newer() {
        assert_eq!(parse_version("v1.2.3"), vec![1, 2, 3]);
        assert_eq!(parse_version("3.0.0-alpha.1"), vec![3, 0, 0]);
        assert_eq!(parse_version(""), vec![0]);

        assert!(is_newer("v3.1.0", Some("3.0.0-alpha.1")));
        assert!(is_newer("v3.0.0", Some("3.0.0-rc.1")));
        assert!(!is_newer("v3.0.0-alpha.1", Some("3.0.0")));
        assert!(is_newer("v3.0.0-rc.1", Some("3.0.0-alpha.2")));
        assert!(!is_newer("v3.0.0", Some("3.0.0")));
        assert!(is_newer("v1.2.1", Some("1.2")));
        assert!(!is_newer("v1.2.0", Some("1.2")));
    }

    #[test]
    fn test_render_notes_and_asset_selection() {
        let md = "## 新特性\n\n- 支持 **编排流** 与 `T3 Code`\n> 纯离线优先\n\n\n* 修复问题";
        let txt = render_notes(md);
        assert_eq!(
            txt,
            "新特性\n\n• 支持 编排流 与 T3 Code\n纯离线优先\n\n• 修复问题"
        );

        let rel = ReleaseInfo {
            tag: "v3.0.0".into(),
            version: vec![3, 0, 0],
            url: "https://github.com/vexel-tech/TCER/releases/tag/v3.0.0".into(),
            notes: String::new(),
            assets: vec![
                ReleaseAsset {
                    name: "tcer-server-linux-x64.tar.gz".into(),
                    download_url: "https://example.com/server".into(),
                    size: None,
                },
                ReleaseAsset {
                    name: "TCER-linux-x64.tar.gz".into(),
                    download_url: "https://example.com/linux-tar".into(),
                    size: None,
                },
                ReleaseAsset {
                    name: "TCER-windows-x64.exe".into(),
                    download_url: "https://example.com/win.exe".into(),
                    size: Some(12_345_678),
                },
                ReleaseAsset {
                    name: "TCER-macos-arm64.app.zip".into(),
                    download_url: "https://example.com/mac.zip".into(),
                    size: Some(11_000_000),
                },
            ],
        };
        assert_eq!(
            asset_for_platform(&rel, "windows", "x86_64")
                .unwrap()
                .name,
            "TCER-windows-x64.exe"
        );
        assert_eq!(
            asset_for_platform(&rel, "macos", "aarch64").unwrap().name,
            "TCER-macos-arm64.app.zip"
        );
        assert!(asset_for_platform(&rel, "linux", "x86_64").is_none());

        let bat = build_windows_updater_bat(
            Path::new(r"\\?\C:\R&D\%TCER%\TCER.exe"),
            Path::new(r"\\?\C:\R&D\%TCER%\TCER.update.exe"),
        );
        assert!(bat.contains(r#"set "EXE=C:\R&D\%%TCER%%\TCER.exe""#));
        assert!(!bat.contains(r"\\?\"));
        assert!(!bat.contains("del \"%EXE%\""));
        assert!(bat.contains("move /Y \"%NEW%\" \"%EXE%\""));
        assert!(bat.contains(r#"if exist "%EXE%" start "" /D "%DIR%" "%EXE%""#));
    }

    #[cfg(windows)]
    #[test]
    fn test_windows_updater_bat_replaces_locked_file_relaunches_and_cleans_up() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!(
            "tcer_upd_test_{}_测试 路径",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp updater test dir");

        let target = dir.join("TCER_fake.cmd");
        let new_file = dir.join("TCER.update.cmd");
        let marker = dir.join("relaunched.txt");
        let bat = dir.join("_tcer_updater.bat");

        fs::write(&target, b"@echo off\r\necho old\r\n").expect("write old target");
        let new_script = format!(
            "@echo off\r\nchcp 65001 >nul 2>nul\r\necho updated>\"{}\"\r\n",
            marker.to_string_lossy()
        );
        fs::write(&new_file, new_script.as_bytes()).expect("write new payload");

        // Hold an exclusive lock (share_mode = 0) on target to simulate a running Windows .exe.
        let lock_handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&target)
            .expect("lock target exclusively");

        // Use `call` for the `.cmd` test fixture so it stays inside the hidden CREATE_NO_WINDOW
        // cmd.exe instead of popping up a Windows Terminal tab via `start "" *.cmd`.
        let script = build_windows_updater_bat_with_launch(
            &target,
            &new_file,
            r#"if exist "%EXE%" call "%EXE%""#,
        );
        fs::write(&bat, script.as_bytes()).expect("write updater bat");
        spawn_windows_updater_bat(&bat).expect("spawn updater bat");

        // Keep target locked for 700ms so the bat must retry after move /Y fails on try 0.
        std::thread::sleep(Duration::from_millis(700));
        assert!(
            new_file.exists(),
            "new file must still exist while target is locked"
        );
        drop(lock_handle);

        // Wait up to 10s for move /Y, relaunch, and self-deletion of _tcer_updater.bat.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if marker.is_file() && !new_file.exists() && !bat.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }

        assert!(
            !new_file.exists(),
            "TCER.update payload should be moved away after unlock"
        );
        assert!(
            marker.is_file(),
            "relaunched binary should have executed and written marker"
        );
        let target_body = fs::read_to_string(&target).unwrap_or_default();
        assert!(
            target_body.contains("updated"),
            "target should contain the updated payload"
        );
        assert!(
            !bat.exists(),
            "_tcer_updater.bat should self-delete after completion"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
