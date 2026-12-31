//! GitHub API helpers: create a private repository and check/download app updates.
//! Updates are verified against the SHA-256 digest published by the GitHub Releases API.

use crate::config;
use reqwest::blocking::Client;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const UPDATE_REPO: &str = "XJungit/ludus";
const API_BASE: &str = "https://api.github.com";

#[derive(Clone, Debug, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    /// GitHub API asset URL used for authenticated private-repository downloads.
    #[serde(skip_serializing)]
    pub api_url: Option<String>,
    pub size: u64,
    pub digest: Option<String>,
    pub html_url: String,
}

fn client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("Ludus/{}", config::app_version()))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

fn api_message(value: &Value) -> Option<String> {
    value
        .get("message")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn github_repo_parts(spec: &str) -> Result<(Option<String>, String), String> {
    let raw = spec.trim();
    if raw.is_empty() {
        return Err("请填写 GitHub 仓库名（owner/repo 或仅仓库名）".to_string());
    }
    let stripped = raw
        .strip_prefix("https://github.com/")
        .or_else(|| raw.strip_prefix("http://github.com/"))
        .unwrap_or(raw);
    let stripped = stripped.trim_end_matches('/').trim_end_matches(".git");
    if stripped.starts_with("http://")
        || stripped.starts_with("https://")
        || stripped.starts_with("ssh://")
        || stripped.starts_with("git@")
        || stripped.starts_with("file:")
        || Path::new(stripped).is_absolute()
    {
        return Err("自动创建仅支持 GitHub 仓库；其他托管平台请手动创建后填写仓库地址".to_string());
    }
    let parts: Vec<&str> = stripped.split('/').filter(|s| !s.is_empty()).collect();
    let validate = |name: &str| -> Result<(), String> {
        if name.is_empty()
            || name.contains('\\')
            || name.contains(' ')
            || name == "."
            || name == ".."
        {
            Err(format!("GitHub 仓库名无效：{name}"))
        } else {
            Ok(())
        }
    };
    match parts.as_slice() {
        [name] => {
            validate(name)?;
            Ok((None, (*name).to_string()))
        }
        [owner, name] => {
            validate(owner)?;
            validate(name)?;
            Ok((Some((*owner).to_string()), (*name).to_string()))
        }
        _ => Err("仓库格式应为 owner/repo 或仅仓库名".to_string()),
    }
}

/// Create a private GitHub repository and return its `owner/name`.
/// Requires a token with permission to create repositories (classic PAT `repo`, or an
/// appropriate fine-grained token).
pub fn create_private_repo(token: &str, spec: &str) -> Result<String, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("自动创建仓库需要 GitHub 访问令牌，请先在设置页填写并保存 Token".to_string());
    }
    let (owner_opt, name) = github_repo_parts(spec)?;
    let http = client(25)?;
    let user_resp = http
        .get(format!("{API_BASE}/user"))
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|e| format!("无法连接 GitHub：{e}"))?;
    let user_status = user_resp.status();
    let user_json: Value = user_resp.json().unwrap_or(Value::Null);
    if !user_status.is_success() {
        return Err(format!(
            "GitHub 令牌校验失败（HTTP {}）：{}",
            user_status.as_u16(),
            api_message(&user_json).unwrap_or_else(|| "请检查 Token 是否有效".to_string())
        ));
    }
    let login = user_json
        .get("login")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let endpoint = match owner_opt {
        Some(owner) if !owner.eq_ignore_ascii_case(&login) => {
            format!("{API_BASE}/orgs/{owner}/repos")
        }
        _ => format!("{API_BASE}/user/repos"),
    };
    let resp = http
        .post(&endpoint)
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .json(&json!({
            "name": name,
            "private": true,
            "description": "Ludus 游戏存档备份",
            "auto_init": true
        }))
        .send()
        .map_err(|e| format!("创建仓库请求失败：{e}"))?;
    let status = resp.status();
    let body: Value = resp.json().unwrap_or(Value::Null);
    if status.is_success() {
        let full = body
            .get("full_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{login}/{name}"));
        return Ok(full);
    }
    let api_msg = api_message(&body).unwrap_or_default();
    let hint = match status.as_u16() {
        401 => "Token 无效或已过期",
        403 => "Token 没有创建仓库的权限（classic PAT 需要 repo 范围；fine-grained PAT 需要相应组织/账号管理权限）",
        404 => "找不到目标组织，或 Token 无权在该组织创建仓库",
        422 if api_msg.to_lowercase().contains("already exists") => "同名仓库已存在（或组织下已有该仓库）",
        _ => "创建仓库失败",
    };
    Err(format!("{hint}（HTTP {}）：{api_msg}", status.as_u16()))
}

/// Parse an update tag/version like `v0.7.0` or `0.7.0-rc.1` into numeric components.
fn version_parts(version: &str) -> Vec<u64> {
    let core = version
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    core.split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

/// True only when `candidate` has a strictly higher numeric version than `current`.
/// Pre-release suffixes are ignored (a beta with the same core version is not offered).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let mut a = version_parts(candidate);
    let mut b = version_parts(current);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

fn latest_release(repo: &str, token: Option<&str>) -> Result<(String, String, Vec<Value>), String> {
    let http = client(20)?;
    let user_agent = format!("Ludus/{}", config::app_version());
    let mut request = http
        .get(format!("{API_BASE}/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", &user_agent);
    if let Some(token) = token.filter(|t| !t.trim().is_empty()) {
        request = request.header("Authorization", format!("Bearer {}", token.trim()));
    }
    let resp = request
        .send()
        .map_err(|e| format!("无法连接 GitHub 检查更新：{e}"))?;
    let status = resp.status();
    let body: Value = resp.json().unwrap_or(Value::Null);
    if !status.is_success() {
        // A token scoped to the backup repository may be rejected here, or it may
        // simply be invalid. Retry anonymously (works for public release repos).
        if token.is_some() {
            if let Ok(fallback) = latest_release(repo, None) {
                return Ok(fallback);
            }
        }
        // The unauthenticated GitHub API is limited to 60 requests/hour per IP.
        // Fall back to the public releases page so shared IPs can still update.
        if matches!(status.as_u16(), 403 | 429) {
            match latest_release_web(repo, &http, &user_agent) {
                Ok(fallback) => return Ok(fallback),
                Err(fallback_err) => {
                    return Err(format!(
                        "检查更新失败（GitHub API HTTP {}）：{}；网页回退也失败：{fallback_err}。若发布仓库是私有仓库，匿名更新检查无法读取 Release，需要将发布仓库设为公开。",
                        status.as_u16(),
                        api_message(&body).unwrap_or_else(|| "GitHub API 请求失败".to_string())
                    ));
                }
            }
        }
        if status.as_u16() == 404 {
            if token.is_some() {
                return Err("检查更新失败（HTTP 404）：当前 GitHub Token 无权访问发布仓库 XJungit/ludus。请在设置中保存一个对该仓库有读取权限的 Token（例如可访问该仓库的 classic PAT），或使用环境变量 LUDUS_UPDATE_TOKEN；也可以将发布仓库设为公开。".to_string());
            }
            return Err("检查更新失败（HTTP 404）：无法读取 GitHub 发布信息。若发布仓库（XJungit/ludus）是私有仓库，匿名更新检查无法访问；请在设置中保存有权限的 GitHub Token，使用 LUDUS_UPDATE_TOKEN，或将发布仓库设为公开。".to_string());
        }
        return Err(format!(
            "检查更新失败（HTTP {}）：{}",
            status.as_u16(),
            api_message(&body).unwrap_or_else(|| "GitHub API 请求失败".to_string())
        ));
    }
    let tag = body
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let html = body
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assets = body
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok((tag, html, assets))
}

/// Resolve the latest release without the REST API: `releases/latest` redirects to the tag page.
/// The installer checksum is fetched lazily from `<installer>.sha256` when a newer version exists.
fn latest_release_web(
    repo: &str,
    http: &Client,
    user_agent: &str,
) -> Result<(String, String, Vec<Value>), String> {
    let resp = http
        .get(format!("https://github.com/{repo}/releases/latest"))
        .header("User-Agent", user_agent)
        .send()
        .map_err(|e| format!("无法连接 GitHub 发布页：{e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("发布页请求失败（HTTP {}）", status.as_u16()));
    }
    let final_url = resp.url().to_string();
    let tag = final_url
        .split("/releases/tag/")
        .nth(1)
        .and_then(|s| s.split(['?', '#', '/']).next())
        .unwrap_or("")
        .to_string();
    if tag.is_empty() {
        return Err("无法从发布页确定最新版本".to_string());
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let name = format!("Ludus-Setup-{version}.exe");
    let download_url = format!("https://github.com/{repo}/releases/download/{tag}/{name}");
    let size = http
        .head(&download_url)
        .header("User-Agent", user_agent)
        .send()
        .ok()
        .and_then(|r| r.content_length())
        .unwrap_or(0);
    let html_url = format!("https://github.com/{repo}/releases/tag/{tag}");
    let assets = vec![json!({
        "name": name,
        "browser_download_url": download_url,
        "size": size,
    })];
    Ok((tag, html_url, assets))
}

fn parse_sha256_text(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|token| token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|token| token.to_ascii_lowercase())
}

/// Fetch the checksum published alongside the installer asset (`<installer>.sha256`).
fn fetch_checksum_asset(download_url: &str, token: Option<&str>) -> Result<String, String> {
    let http = client(20)?;
    let mut request = http
        .get(format!("{download_url}.sha256"))
        .header("User-Agent", format!("Ludus/{}", config::app_version()));
    if let Some(token) = token.filter(|t| !t.trim().is_empty()) {
        request = request.header("Authorization", format!("Bearer {}", token.trim()));
    }
    let resp = request
        .send()
        .map_err(|e| format!("无法下载安装包校验文件：{e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!(
            "该版本未提供安装包校验文件（.sha256，HTTP {}），请稍后重试或前往发布页手动下载。",
            status.as_u16()
        ));
    }
    let text = resp
        .text()
        .map_err(|e| format!("读取安装包校验文件失败：{e}"))?;
    let hex = parse_sha256_text(&text)
        .ok_or_else(|| "安装包校验文件格式无效，已拒绝更新。".to_string())?;
    Ok(format!("sha256:{hex}"))
}

/// Check the latest GitHub Release. Returns None when the installed version is current.
pub fn check_for_update(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    check_for_update_with_token(current_version, None)
}

/// Like [`check_for_update`], but authenticates to the GitHub API when `token` is set.
/// This makes update checks work for private release repositories the token can read.
pub fn check_for_update_with_token(
    current_version: &str,
    token: Option<&str>,
) -> Result<Option<UpdateInfo>, String> {
    let (tag, html_url, assets) = latest_release(UPDATE_REPO, token)?;
    if tag.is_empty() || !is_newer(&tag, current_version) {
        return Ok(None);
    }
    let asset = assets
        .iter()
        .find(|asset| {
            asset
                .get("name")
                .and_then(|v| v.as_str())
                .map(|n| n.starts_with("Ludus-Setup-") && n.ends_with(".exe"))
                .unwrap_or(false)
        })
        .ok_or_else(|| format!("版本 {tag} 还没有可用的 Windows 安装包，请稍后重试"))?;
    let name = asset
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let url = asset
        .get("browser_download_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let size = asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    let digest = asset
        .get("digest")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    if url.is_empty() {
        return Err("更新资产缺少下载地址".to_string());
    }
    let digest = match digest {
        Some(value) => Some(value),
        None => Some(fetch_checksum_asset(&url, token)?),
    };
    let api_url = asset
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        asset_name: name,
        download_url: url,
        api_url,
        size,
        digest,
        html_url,
    }))
}

fn hex_sha256(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download the installer to `<data>/updates/` and verify its SHA-256 against the GitHub API
/// asset digest. Refuses to install when no digest is published.
pub fn download_update(
    info: &UpdateInfo,
    progress: &dyn Fn(&str),
    token: Option<&str>,
) -> Result<PathBuf, String> {
    let digest = info
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or_else(|| {
            "GitHub 未提供该资产的 SHA-256 摘要，为保证安全已停止自动下载；请前往 Release 页面手动下载。"
                .to_string()
        })?;
    let safe_name = Path::new(&info.asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| s.starts_with("Ludus-Setup-") && s.ends_with(".exe"))
        .ok_or_else(|| "更新资产文件名不安全".to_string())?;
    let dir = config::updates_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败：{e}"))?;
    let target = dir.join(safe_name);
    let tmp = dir.join(format!("{safe_name}.part"));
    progress(&format!("正在下载 {}…", safe_name));
    let http = client(600)?;
    let user_agent = format!("Ludus/{}", config::app_version());
    let token = token.filter(|t| !t.trim().is_empty());
    let mut response = if let (Some(token), Some(api_url)) = (token, info.api_url.as_deref()) {
        http.get(api_url)
            .header("Accept", "application/octet-stream")
            .header("Authorization", format!("Bearer {}", token.trim()))
            .header("User-Agent", &user_agent)
            .send()
            .map_err(|e| format!("下载更新失败：{e}"))?
    } else {
        http.get(&info.download_url)
            .header("User-Agent", &user_agent)
            .send()
            .map_err(|e| format!("下载更新失败：{e}"))?
    };
    // If the token cannot read the release repository, try the anonymous URL
    // (works when the repository is public).
    if !response.status().is_success() && token.is_some() {
        let retry = http
            .get(&info.download_url)
            .header("User-Agent", &user_agent)
            .send()
            .map_err(|e| format!("下载更新失败：{e}"))?;
        if retry.status().is_success() {
            response = retry;
        }
    }
    if !response.status().is_success() {
        return Err(format!(
            "下载更新失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let mut resp = response;
    let mut file = fs::File::create(&tmp).map_err(|e| format!("创建更新文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        if let Err(err) = crate::cancel::check() {
            drop(file);
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("读取更新数据失败：{e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入更新文件失败：{e}"))?;
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    file.flush().map_err(|e| format!("写入更新文件失败：{e}"))?;
    drop(file);
    let actual = hex_sha256(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(digest) {
        let _ = fs::remove_file(&tmp);
        return Err("更新安装包 SHA-256 校验失败，已删除下载文件；请勿运行它".to_string());
    }
    if info.size > 0 && total != info.size {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "更新安装包大小不一致（预期 {}，实际 {total}），已删除下载文件",
            info.size
        ));
    }
    if target.exists() {
        fs::remove_file(&target).map_err(|e| format!("替换旧更新文件失败：{e}"))?;
    }
    fs::rename(&tmp, &target).map_err(|e| format!("保存更新安装包失败：{e}"))?;
    progress("SHA-256 校验通过");
    Ok(target)
}

/// Launch the verified Inno Setup installer silently. It closes the running app via its
/// AppMutex and installs the new version; no admin prompt is required.
pub fn launch_installer(path: &Path) -> Result<(), String> {
    let mut cmd = Command::new(path);
    cmd.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
        "/TASKS=desktopicon",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("启动更新安装程序失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("v0.7.0", "0.6.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.6.0", "0.6.0"));
        assert!(!is_newer("0.6.0", "0.6.1"));
        assert!(!is_newer("0.7.0-rc.1", "0.7.0"));
        assert!(is_newer("v0.8.0", "0.7.0"));
        assert!(!is_newer("v0.7.0", "0.7.0-beta.1"));
    }

    #[test]
    fn sha256_checksum_parsing() {
        let hex = "A".repeat(64);
        assert_eq!(
            parse_sha256_text(&format!("{hex}  Ludus-Setup-0.8.0.exe")),
            Some("a".repeat(64))
        );
        assert_eq!(
            parse_sha256_text(&format!("SHA256 (x) = {hex}\n")),
            Some("a".repeat(64))
        );
        assert_eq!(parse_sha256_text("not a checksum"), None);
    }

    #[test]
    fn repo_spec_parsing() {
        assert_eq!(
            github_repo_parts("owner/repo").unwrap(),
            (Some("owner".to_string()), "repo".to_string())
        );
        assert_eq!(
            github_repo_parts("repo").unwrap(),
            (None, "repo".to_string())
        );
        assert_eq!(
            github_repo_parts("https://github.com/owner/repo.git").unwrap(),
            (Some("owner".to_string()), "repo".to_string())
        );
        assert!(github_repo_parts("git@github.com:owner/repo.git").is_err());
        assert!(github_repo_parts("C:\\tmp\\repo.git").is_err());
    }

    /// Opt-in live test: set LUDUS_UPDATE_TOKEN to a token that can read the release repo.
    #[test]
    #[ignore = "requires LUDUS_UPDATE_TOKEN with read access to the release repository"]
    fn authenticated_private_asset_download() {
        let token = std::env::var("LUDUS_UPDATE_TOKEN").expect("set LUDUS_UPDATE_TOKEN");
        let (tag, html_url, assets) = latest_release(UPDATE_REPO, Some(&token)).expect("release");
        let asset = assets
            .iter()
            .find(|a| {
                a.get("name")
                    .and_then(|v| v.as_str())
                    .map(|n| n.starts_with("Ludus-Setup-") && n.ends_with(".exe"))
                    .unwrap_or(false)
            })
            .expect("installer asset");
        let name = asset["name"].as_str().unwrap().to_string();
        let info = UpdateInfo {
            version: tag.trim_start_matches('v').to_string(),
            tag,
            asset_name: name,
            download_url: asset["browser_download_url"].as_str().unwrap().to_string(),
            api_url: asset
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            size: asset["size"].as_u64().unwrap_or(0),
            digest: asset
                .get("digest")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            html_url,
        };
        let home = std::env::temp_dir().join(format!("ludus_update_dl_{}", std::process::id()));
        std::env::set_var("LUDUS_HOME", &home);
        let path = download_update(&info, &|_| {}, Some(&token)).expect("download");
        assert!(path.is_file());
        assert!(std::fs::metadata(&path).unwrap().len() > 1_000_000);
        let _ = std::fs::remove_dir_all(&home);
    }
}
