use ludus::config;
use ludus::lockprobe;
use ludus::model::{CloudWorldInfo, Config, RetentionMode, WorldInfo};
use ludus::service::AppService;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "Ludus CLI —— Minecraft 存档备份 / 恢复 / 校验

用法：
  ludus-cli [--json] <命令> [选项]

全局选项：
  --json      结果以 JSON 输出到标准输出（进度仍输出到标准错误）
  -h, --help  显示本帮助
  --version   显示版本

命令：
  status                          显示配置、仓库、存档数量与同步状态
  list [--cloud]                  列出本地存档；--cloud 列出云端仓库中的存档
  scan [--deep]                   扫描本地存档并计算指纹；--deep 强制重读全部文件
  backup [--world <存档>] [--all] [--force] [--conflict-copy]
                                  备份指定存档或全部本地存档；--force 跳过游戏占用检查并强制提交
  snapshots [--world <存档>] [--limit N]
                                  列出快照（默认每世界 50 条）；云端独有存档需加 --world
  restore --world <存档> [--commit <SHA>] [--replace]
                                  从快照恢复；默认恢复到新目录，--replace 替换现有存档（先备份原存档）
  verify [--world <存档>] [--commit <SHA>]
                                  校验仓库完整性与清单；失败时退出码为 1
  prune [--apply] [--mode fixed|daily|gfs|all] [--keep N] [--daily N] [--weekly N] [--monthly N]
                                  默认只预览当前/指定保留策略将删除的快照；--apply 才会清理并推送
  gc                              回收本地 Git 空间
  test                            测试仓库连接
  diagnostics                     导出脱敏诊断信息到数据目录 diagnostics/（不上传）
  repo-create <仓库名或 owner/repo> [--save]
                                  用已保存的 GitHub Token 创建私有仓库；--save 写入配置
  update-check                    检查是否有新版本（使用已保存 Token 或 LUDUS_UPDATE_TOKEN）

说明：
  --world 可填存档名称（唯一时）或 key（含空格时加引号）。
  退出码：0 成功，1 运行失败/校验未通过，2 参数错误。
";

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let json_mode = raw.iter().any(|a| a == "--json");
    let args: Vec<String> = raw.into_iter().filter(|a| a != "--json").collect();
    if args.iter().any(|a| a == "-h" || a == "--help")
        || args.first().map(|s| s.as_str()) == Some("help")
    {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") || args.first().map(|s| s.as_str()) == Some("version")
    {
        println!("ludus-cli {}", config::app_version());
        return ExitCode::SUCCESS;
    }
    if args.is_empty() {
        print!("{HELP}");
        return ExitCode::from(2);
    }
    let cmd = args[0].as_str();
    let rest = &args[1..];
    match run(cmd, rest, json_mode) {
        Ok(code) => ExitCode::from(code),
        Err(CliError::Usage(msg)) => {
            fail(json_mode, 2, &msg);
            ExitCode::from(2)
        }
        Err(CliError::Runtime(msg)) => {
            fail(json_mode, 1, &msg);
            ExitCode::from(1)
        }
    }
}

enum CliError {
    Usage(String),
    Runtime(String),
}

impl From<String> for CliError {
    fn from(value: String) -> Self {
        Self::Runtime(value)
    }
}

fn fail(json_mode: bool, code: u8, msg: &str) {
    if json_mode {
        println!("{}", json!({"ok": false, "error": msg}));
    } else {
        eprintln!("错误：{msg}");
        if code == 2 {
            eprintln!("使用 ludus-cli --help 查看用法。");
        }
    }
}

fn emit(json_mode: bool, value: Value, human: String) {
    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
        );
    } else {
        println!("{human}");
    }
}

fn log_progress(msg: &str) {
    eprintln!("[ludus] {msg}");
}

fn progress() -> Option<&'static dyn Fn(&str)> {
    Some(&log_progress)
}

fn short_sha(sha: &str) -> &str {
    &sha[..8.min(sha.len())]
}

struct Parsed {
    flags: Vec<String>,
    opts: HashMap<String, String>,
    pos: Vec<String>,
}

impl Parsed {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut p = Parsed {
            flags: Vec::new(),
            opts: HashMap::new(),
            pos: Vec::new(),
        };
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if let Some(rest) = a.strip_prefix("--") {
                let (name, inline) = match rest.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (rest, None),
                };
                if is_bool_flag(name) {
                    if inline.is_some() {
                        return Err(format!("选项 --{name} 不接受参数。"));
                    }
                    p.flags.push(name.to_string());
                } else if is_value_flag(name) {
                    let value = match inline {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i)
                                .cloned()
                                .ok_or_else(|| format!("选项 --{name} 缺少参数。"))?
                        }
                    };
                    p.opts.insert(name.to_string(), value);
                } else {
                    return Err(format!("未知选项：--{name}"));
                }
            } else if a.starts_with('-') {
                return Err(format!("未知选项：{a}"));
            } else {
                p.pos.push(a.clone());
            }
            i += 1;
        }
        Ok(p)
    }

    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.get(name).map(|s| s.as_str())
    }
}

fn is_bool_flag(name: &str) -> bool {
    matches!(
        name,
        "cloud"
            | "deep"
            | "all"
            | "force"
            | "conflict-copy"
            | "replace"
            | "dry-run"
            | "apply"
            | "save"
    )
}

fn is_value_flag(name: &str) -> bool {
    matches!(
        name,
        "world" | "commit" | "limit" | "mode" | "keep" | "daily" | "weekly" | "monthly"
    )
}

fn parse_usize(name: &str, raw: &str) -> Result<usize, String> {
    raw.trim()
        .parse::<usize>()
        .map_err(|_| format!("{name} 需要非负整数，收到：{raw}"))
}

fn world_json(svc: &AppService, state: &ludus::model::AppState, w: &WorldInfo) -> Value {
    let sync = svc.sync_state(state, &w.key);
    json!({
        "key": w.key,
        "name": w.name,
        "instance": w.instance,
        "source": w.source.to_string_lossy(),
        "root": w.root.to_string_lossy(),
        "repo_path": w.repo_path(),
        "synced": sync.synced,
        "last_commit": sync.commit,
        "last_backup_at": sync.last_backup_at,
    })
}

fn cloud_json(c: &CloudWorldInfo) -> Value {
    json!({
        "key": c.key,
        "name": c.name,
        "instance": c.instance,
        "last_backup_at": c.last_backup_at,
        "last_commit": c.last_commit,
        "repo_path": c.repo_path,
        "local_exists": c.local_exists,
        "target_parent": c.target_parent,
    })
}

fn match_worlds(worlds: &[WorldInfo], spec: &str) -> Result<WorldInfo, String> {
    if let Some(w) = worlds.iter().find(|w| w.key == spec) {
        return Ok(w.clone());
    }
    let by_name: Vec<&WorldInfo> = worlds
        .iter()
        .filter(|w| w.name == spec || w.name.eq_ignore_ascii_case(spec))
        .collect();
    match by_name.len() {
        1 => Ok(by_name[0].clone()),
        0 => Err(format!("找不到存档：{spec}")),
        _ => Err(format!(
            "有多个名为 {spec} 的存档，请用 key 指定：{}",
            by_name
                .iter()
                .map(|w| w.key.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )),
    }
}

fn pick_cloud<'a>(clouds: &'a [CloudWorldInfo], spec: &str) -> Result<&'a CloudWorldInfo, String> {
    if let Some(c) = clouds.iter().find(|c| c.key == spec) {
        return Ok(c);
    }
    let by_name: Vec<&CloudWorldInfo> = clouds
        .iter()
        .filter(|c| c.name == spec || c.name.eq_ignore_ascii_case(spec))
        .collect();
    match by_name.len() {
        1 => Ok(by_name[0]),
        0 => Err(format!("找不到存档：{spec}（本地与云端均未找到）")),
        _ => Err(format!(
            "有多个名为 {spec} 的云端存档，请用 key 指定：{}",
            by_name
                .iter()
                .map(|c| c.key.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )),
    }
}

fn world_from_cloud(c: &CloudWorldInfo) -> WorldInfo {
    let parent = PathBuf::from(&c.target_parent);
    WorldInfo {
        key: c.key.clone(),
        name: c.name.clone(),
        instance: c.instance.clone(),
        source: parent.join(&c.name),
        root: parent,
    }
}

fn resolve_world(
    svc: &AppService,
    cfg: &Config,
    spec: &str,
    allow_cloud: bool,
) -> Result<WorldInfo, String> {
    let worlds = svc.list_worlds(cfg);
    match match_worlds(&worlds, spec) {
        Ok(w) => Ok(w),
        Err(local_err) => {
            if !allow_cloud || cfg.repo.trim().is_empty() {
                return Err(local_err);
            }
            let clouds = svc.list_cloud_worlds(cfg, progress())?;
            match pick_cloud(&clouds, spec) {
                Ok(c) => Ok(world_from_cloud(c)),
                Err(cloud_err) => {
                    if cloud_err.contains("多个") {
                        Err(cloud_err)
                    } else {
                        Err(local_err)
                    }
                }
            }
        }
    }
}

fn run(cmd: &str, rest: &[String], json_mode: bool) -> Result<u8, CliError> {
    let parsed = Parsed::parse(rest).map_err(CliError::Usage)?;
    if cmd != "repo-create" && !parsed.pos.is_empty() {
        return Err(CliError::Usage(format!(
            "命令 {cmd} 不接受位置参数：{}",
            parsed.pos.join(" ")
        )));
    }
    let p = &parsed;
    let svc = AppService;
    match cmd {
        "status" => {
            let cfg = svc.get_config();
            let state = svc.get_state();
            let worlds = svc.list_worlds(&cfg);
            let synced = worlds
                .iter()
                .filter(|w| svc.sync_state(&state, &w.key).synced)
                .count();
            let roots: Vec<String> = svc
                .effective_roots(&cfg)
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            let repo_size = svc.repo_size();
            let value = json!({
                "ok": true,
                "version": config::app_version(),
                "home": config::get_home().to_string_lossy(),
                "repo": cfg.repo,
                "branch": cfg.branch,
                "roots": cfg.roots,
                "effective_roots": roots,
                "token_configured": !cfg.token_enc.trim().is_empty(),
                "auto_backup": {
                    "enabled": cfg.auto_backup.enabled,
                    "interval_minutes": cfg.auto_backup.interval_minutes,
                    "backup_on_exit": cfg.auto_backup.backup_on_exit,
                },
                "retention": cfg.retention,
                "close_to_tray": cfg.close_to_tray,
                "worlds": worlds.len(),
                "synced_worlds": synced,
                "repo_size_bytes": repo_size,
            });
            let human = format!(
                "Ludus {}\n数据目录：{}\n仓库：{}\n分支：{}\nToken：{}\n根目录：{}\n自动备份：{}（间隔 {} 分钟，退出世界后备份：{}）\n保留策略：{}（keep={}, daily={}, weekly={}, monthly={}）\n本地存档：{} 个，已同步 {} 个\n仓库大小：{} 字节",
                config::app_version(),
                config::get_home().display(),
                if cfg.repo.trim().is_empty() { "（未配置）" } else { cfg.repo.as_str() },
                cfg.branch,
                if cfg.token_enc.trim().is_empty() { "（未配置）" } else { "（已保存）" },
                roots.join("；"),
                if cfg.auto_backup.enabled { "已启用" } else { "已关闭" },
                cfg.auto_backup.interval_minutes,
                if cfg.auto_backup.backup_on_exit { "是" } else { "否" },
                cfg.retention.mode.label(),
                cfg.retention.keep,
                cfg.retention.daily,
                cfg.retention.weekly,
                cfg.retention.monthly,
                worlds.len(),
                synced,
                repo_size
            );
            emit(json_mode, value, human);
            Ok(0)
        }
        "list" => {
            let cfg = svc.get_config();
            if p.has("cloud") {
                let clouds = svc.list_cloud_worlds(&cfg, progress())?;
                let rows: Vec<Value> = clouds.iter().map(cloud_json).collect();
                let mut human = String::new();
                for c in &clouds {
                    human.push_str(&format!(
                        "{}  [{}]  快照 {}  {}  本地：{}\n  恢复目录：{}\n  key：{}\n",
                        c.name,
                        c.instance,
                        short_sha(&c.last_commit),
                        c.last_backup_at,
                        if c.local_exists {
                            "存在"
                        } else {
                            "不存在"
                        },
                        c.target_parent,
                        c.key
                    ));
                }
                if clouds.is_empty() {
                    human.push_str("云端仓库中没有存档。");
                }
                emit(
                    json_mode,
                    json!({"ok": true, "worlds": rows}),
                    human.trim_end().to_string(),
                );
            } else {
                let state = svc.get_state();
                let worlds = svc.list_worlds(&cfg);
                let rows: Vec<Value> = worlds.iter().map(|w| world_json(&svc, &state, w)).collect();
                let mut human = String::new();
                for w in &worlds {
                    let s = svc.sync_state(&state, &w.key);
                    human.push_str(&format!(
                        "{}  [{}]  {}  key={}\n  路径：{}\n",
                        w.name,
                        w.instance,
                        if s.synced {
                            format!("已同步 {}", short_sha(s.commit.as_deref().unwrap_or("")))
                        } else {
                            "未同步".to_string()
                        },
                        w.key,
                        w.source.display()
                    ));
                }
                if worlds.is_empty() {
                    human.push_str("没有发现本地存档。");
                }
                emit(
                    json_mode,
                    json!({"ok": true, "worlds": rows}),
                    human.trim_end().to_string(),
                );
            }
            Ok(0)
        }
        "scan" => {
            let cfg = svc.get_config();
            let deep = p.has("deep");
            let scans = svc.scan_worlds_with(&cfg, deep);
            let state = svc.get_state();
            let mut rows = Vec::new();
            let mut human = format!(
                "发现 {} 个存档（{}）：\n",
                scans.len(),
                if deep {
                    "深度扫描，全量重读文件"
                } else {
                    "缓存扫描"
                }
            );
            for s in &scans {
                let w = &s.world;
                let sync = svc.sync_state(&state, &w.key);
                let stored_match = state
                    .worlds
                    .get(&w.key)
                    .map(|info| info.fingerprint == s.fingerprint)
                    .unwrap_or(false);
                let modified = s.modified.map(|t| {
                    chrono::DateTime::<chrono::Local>::from(t)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                });
                let changed = !sync.synced || !stored_match;
                rows.push(json!({
                    "key": w.key,
                    "name": w.name,
                    "instance": w.instance,
                    "source": w.source.to_string_lossy(),
                    "file_count": s.file_count,
                    "size_mb": s.size_mb,
                    "modified": modified,
                    "fingerprint": s.fingerprint,
                    "synced": sync.synced,
                    "changed_since_backup": changed,
                }));
                human.push_str(&format!(
                    "  {}  [{}]  {} 个文件  {:.2} MB  {}\n",
                    w.name,
                    w.instance,
                    s.file_count,
                    s.size_mb,
                    if sync.synced && stored_match {
                        "已同步"
                    } else {
                        "未同步/有变化"
                    }
                ));
            }
            emit(
                json_mode,
                json!({"ok": true, "deep": deep, "worlds": rows}),
                human.trim_end().to_string(),
            );
            Ok(0)
        }
        "backup" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            if p.has("all") && p.opt("world").is_some() {
                return Err(CliError::Usage("--world 与 --all 不能同时使用。".into()));
            }
            let local = svc.list_worlds(&cfg);
            let worlds = if let Some(spec) = p.opt("world") {
                vec![match_worlds(&local, spec)?]
            } else {
                local
            };
            if worlds.is_empty() {
                return Err(CliError::Runtime("没有发现可备份的本地存档。".into()));
            }
            let locked: Vec<String> = worlds
                .iter()
                .filter(|w| lockprobe::world_in_use(&w.source))
                .map(|w| w.name.clone())
                .collect();
            if !locked.is_empty() && !p.has("force") {
                return Err(CliError::Runtime(format!(
                    "存档仍被游戏占用：{}。请退出游戏后重试；确需强制备份请加 --force。",
                    locked.join("、")
                )));
            }
            let force = p.has("force");
            let result = svc.backup(&cfg, &worlds, p.has("conflict-copy"), force, progress())?;
            let value = json!({
                "ok": true,
                "changed": result.changed,
                "conflict_copy": result.conflict_copy,
                "commit": result.commit,
                "worlds": result.worlds,
            });
            let human = if result.changed {
                format!(
                    "备份完成，提交：{}{}",
                    result.commit.clone().unwrap_or_default(),
                    if result.conflict_copy {
                        "（已保存冲突副本）"
                    } else {
                        ""
                    }
                )
            } else {
                "没有需要提交的改动（存档内容与上次备份一致，或冲突副本无变化）。".to_string()
            };
            emit(json_mode, value, human);
            Ok(0)
        }
        "snapshots" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            let limit = match p.opt("limit") {
                Some(v) => {
                    let n = parse_usize("--limit", v).map_err(CliError::Usage)?;
                    if n == 0 || n > 5000 {
                        return Err(CliError::Usage("--limit 需在 1–5000 之间。".into()));
                    }
                    n
                }
                None => 50,
            };
            let worlds = if let Some(spec) = p.opt("world") {
                vec![resolve_world(&svc, &cfg, spec, true)?]
            } else {
                svc.list_worlds(&cfg)
            };
            if worlds.is_empty() {
                return Err(CliError::Runtime(
                    "没有发现本地存档；可用 --world 指定云端存档名称。".into(),
                ));
            }
            let mut rows = Vec::new();
            let mut human = String::new();
            for w in &worlds {
                let snaps = svc.history(&cfg, w, limit)?;
                human.push_str(&format!(
                    "{}（{}）共 {} 条快照（最多显示 {}）：\n",
                    w.name,
                    w.instance,
                    snaps.len(),
                    limit
                ));
                if snaps.is_empty() {
                    human.push_str("  （无快照）\n");
                    continue;
                }
                for s in &snaps {
                    rows.push(json!({
                        "world": w.name,
                        "world_key": w.key,
                        "sha": s.sha,
                        "date": s.date,
                        "message": s.message,
                        "note": s.note,
                        "protected": s.protected,
                    }));
                    human.push_str(&format!(
                        "  {}{}  {}  {}{}\n",
                        if s.protected { "★ " } else { "" },
                        s.sha,
                        s.date,
                        s.message,
                        if s.note.is_empty() {
                            String::new()
                        } else {
                            format!("  [备注] {}", s.note)
                        }
                    ));
                }
            }
            emit(
                json_mode,
                json!({"ok": true, "snapshots": rows}),
                human.trim_end().to_string(),
            );
            Ok(0)
        }
        "restore" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            let spec = p
                .opt("world")
                .ok_or_else(|| CliError::Usage("restore 需要 --world <存档>。".into()))?;
            let commit = p.opt("commit");
            let replace = p.has("replace");
            let res = if let Ok(w) = match_worlds(&svc.list_worlds(&cfg), spec) {
                svc.restore(&cfg, &w, commit, replace, progress())?
            } else {
                if replace {
                    return Err(CliError::Runtime(
                        "本地没有这个存档，无法使用 --replace；去掉 --replace 将恢复到目标目录。"
                            .into(),
                    ));
                }
                let clouds = svc.list_cloud_worlds(&cfg, progress())?;
                let cloud = pick_cloud(&clouds, spec)?;
                svc.restore(&cfg, &world_from_cloud(cloud), commit, false, progress())?
            };
            let value = json!({
                "ok": true,
                "action": res.action,
                "path": res.path,
                "backup": res.backup,
                "commit": res.commit,
            });
            let human = format!(
                "恢复完成。\n保存位置：{}\n来源快照：{}\n方式：{}{}",
                res.path,
                res.commit,
                if res.action == "replace" {
                    "替换现有存档"
                } else {
                    "恢复到新目录"
                },
                res.backup
                    .as_ref()
                    .map(|b| format!("\n原存档备份：{b}"))
                    .unwrap_or_default()
            );
            emit(json_mode, value, human);
            Ok(0)
        }
        "verify" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            let world = match p.opt("world") {
                Some(spec) => Some(resolve_world(&svc, &cfg, spec, true)?),
                None => None,
            };
            let report = svc.verify_backup(&cfg, world.as_ref(), p.opt("commit"), progress())?;
            let ok = report.ok();
            let value = json!({
                "ok": ok,
                "verified": ok,
                "commit": report.commit,
                "fsck_ok": report.fsck_ok,
                "fsck_error": report.fsck_error,
                "manifests_checked": report.manifests_checked,
                "files_checked": report.files_checked,
                "legacy_snapshots": report.legacy_snapshots,
                "mismatches": report.mismatches,
            });
            let mut human = format!(
                "快照：{}\nGit 完整性（fsck）：{}\n校验清单：{} 个世界，{} 个文件\n",
                report.commit,
                if report.fsck_ok { "通过" } else { "失败" },
                report.manifests_checked,
                report.files_checked
            );
            if !report.fsck_error.trim().is_empty() {
                human.push_str(&format!("fsck 错误：{}\n", report.fsck_error));
            }
            if report.legacy_snapshots > 0 {
                human.push_str("该快照早于校验清单功能，仅完成了 Git 完整性检查。\n");
            }
            if ok {
                human.push_str("结果：通过，备份内容与校验清单一致。");
            } else {
                human.push_str("结果：未通过，发现问题：\n");
                for item in report.mismatches.iter().take(20) {
                    human.push_str(&format!("  - {item}\n"));
                }
                if report.mismatches.len() > 20 {
                    human.push_str(&format!("  … 另有 {} 项\n", report.mismatches.len() - 20));
                }
            }
            emit(json_mode, value, human.trim_end().to_string());
            Ok(if ok { 0 } else { 1 })
        }
        "prune" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            if p.has("dry-run") && p.has("apply") {
                return Err(CliError::Usage(
                    "--dry-run 与 --apply 不能同时使用。".into(),
                ));
            }
            let mode = match p.opt("mode").map(|s| s.to_ascii_lowercase()).as_deref() {
                None => None,
                Some("fixed") => Some(RetentionMode::Fixed),
                Some("daily") => Some(RetentionMode::Daily),
                Some("gfs") => Some(RetentionMode::Gfs),
                Some("all") => Some(RetentionMode::All),
                Some(other) => {
                    return Err(CliError::Usage(format!(
                        "--mode 无效：{other}（可选 fixed、daily、gfs、all）"
                    )))
                }
            };
            let any_override = mode.is_some()
                || p.opt("keep").is_some()
                || p.opt("daily").is_some()
                || p.opt("weekly").is_some()
                || p.opt("monthly").is_some();
            let mut policy = cfg.retention.clone();
            if any_override {
                if let Some(m) = mode {
                    policy.mode = m;
                }
                if let Some(v) = p.opt("keep") {
                    policy.keep = parse_usize("--keep", v).map_err(CliError::Usage)?;
                }
                if let Some(v) = p.opt("daily") {
                    policy.daily = parse_usize("--daily", v).map_err(CliError::Usage)?;
                }
                if let Some(v) = p.opt("weekly") {
                    policy.weekly = parse_usize("--weekly", v).map_err(CliError::Usage)?;
                }
                if let Some(v) = p.opt("monthly") {
                    policy.monthly = parse_usize("--monthly", v).map_err(CliError::Usage)?;
                }
                if policy.keep < 1 || policy.keep > 10_000 {
                    return Err(CliError::Usage("--keep 需在 1–10000 之间。".into()));
                }
                if policy.daily < 1 || policy.daily > 3_650 {
                    return Err(CliError::Usage("--daily 需在 1–3650 之间。".into()));
                }
                if policy.weekly > 520 {
                    return Err(CliError::Usage("--weekly 需在 0–520 之间。".into()));
                }
                if policy.monthly > 1_200 {
                    return Err(CliError::Usage("--monthly 需在 0–1200 之间。".into()));
                }
            }
            let apply = p.has("apply");
            let before = svc.repo_size();
            let result = if apply {
                svc.prune_history_policy(&cfg, &policy, progress())?
            } else {
                svc.preview_prune(&cfg, &policy, progress())?
            };
            let after = if apply { svc.repo_size() } else { before };
            let rows: Vec<Value> = result
                .removed_snapshots
                .iter()
                .map(|s| {
                    json!({
                        "sha": s.sha,
                        "date": s.date,
                        "message": s.message,
                        "note": s.note,
                        "protected": s.protected,
                    })
                })
                .collect();
            let value = json!({
                "ok": true,
                "applied": apply,
                "policy": {
                    "mode": policy.mode,
                    "keep": policy.keep,
                    "daily": policy.daily,
                    "weekly": policy.weekly,
                    "monthly": policy.monthly,
                },
                "removed": result.removed,
                "kept": result.kept,
                "protected_kept": result.protected_kept,
                "new_head": result.new_head,
                "dry_run": result.dry_run,
                "before_bytes": before,
                "after_bytes": after,
                "removed_snapshots": rows,
            });
            let mut human = format!(
                "保留策略：{}（keep={}, daily={}, weekly={}, monthly={}）\n",
                policy.mode.label(),
                policy.keep,
                policy.daily,
                policy.weekly,
                policy.monthly
            );
            if apply {
                human.push_str(&format!(
                    "已清理 {} 个快照，保留 {} 个（其中置顶保护 {} 个）。\n仓库大小：{} → {} 字节\n",
                    result.removed,
                    result.kept,
                    result.protected_kept,
                    before,
                    after
                ));
            } else {
                human.push_str(&format!(
                    "预览（未执行）：将删除 {} 个快照，保留 {} 个（其中置顶保护 {} 个）。\n确认后加 --apply 执行。\n",
                    result.removed, result.kept, result.protected_kept
                ));
            }
            for s in result.removed_snapshots.iter().take(20) {
                human.push_str(&format!(
                    "  - {}  {}  {}\n",
                    short_sha(&s.sha),
                    s.date,
                    s.message
                ));
            }
            if result.removed_snapshots.len() > 20 {
                human.push_str(&format!(
                    "  … 另有 {} 个\n",
                    result.removed_snapshots.len() - 20
                ));
            }
            emit(json_mode, value, human.trim_end().to_string());
            Ok(0)
        }
        "gc" => {
            let cfg = svc.get_config();
            svc.ensure_configured(&cfg)?;
            let before = svc.repo_size();
            svc.run_gc(&cfg, progress())?;
            let after = svc.repo_size();
            emit(
                json_mode,
                json!({"ok": true, "before_bytes": before, "after_bytes": after}),
                format!(
                    "本地 Git 对象已整理。\n仓库大小：{} → {} 字节",
                    before, after
                ),
            );
            Ok(0)
        }
        "test" => {
            let cfg = svc.get_config();
            let head = svc.test_connection(&cfg, progress())?;
            let human = match &head {
                Some(h) => format!("连接成功，远端 HEAD：{h}"),
                None => "连接成功，远端仓库当前为空。".to_string(),
            };
            emit(json_mode, json!({"ok": true, "remote_head": head}), human);
            Ok(0)
        }
        "diagnostics" => {
            let path = svc.export_diagnostics()?;
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            emit(
                json_mode,
                json!({"ok": true, "path": path.to_string_lossy(), "size_bytes": size}),
                format!(
                    "诊断信息已导出（仅供本地排查，未自动上传）：\n{}\n大小：{} 字节",
                    path.display(),
                    size
                ),
            );
            Ok(0)
        }
        "repo-create" => {
            let spec = p.pos.first().map(|s| s.as_str()).ok_or_else(|| {
                CliError::Usage("用法：ludus-cli repo-create <仓库名或 owner/repo> [--save]".into())
            })?;
            if p.pos.len() > 1 {
                return Err(CliError::Usage("repo-create 只接受一个仓库名参数。".into()));
            }
            let mut cfg = svc.get_config();
            let full = svc.create_private_repo(&cfg, spec)?;
            let mut saved = false;
            if p.has("save") {
                cfg.repo = full.clone();
                config::save_config(&cfg)?;
                saved = true;
            }
            let human = if saved {
                format!(
                    "已创建私有仓库并写入配置：{full}\n分支：{}（若远端默认分支不同请调整）",
                    cfg.branch
                )
            } else {
                format!(
                    "已创建私有仓库：{full}\n请在图形界面设置页填写该仓库并保存，或加 --save 直接写入配置。"
                )
            };
            emit(
                json_mode,
                json!({"ok": true, "full_name": full, "saved": saved}),
                human,
            );
            Ok(0)
        }
        "update-check" => {
            let current = config::app_version();
            match svc.check_update()? {
                Some(info) => {
                    let value = json!({
                        "ok": true,
                        "current": current,
                        "update_available": true,
                        "latest": info,
                    });
                    let human = format!(
                        "发现新版本 {}（当前 {}）。\n安装包：{}（{} 字节）\n可在图形界面点击“检查更新”下载并安装。\n发布页：{}",
                        info.version, current, info.asset_name, info.size, info.html_url
                    );
                    emit(json_mode, value, human);
                }
                None => {
                    emit(
                        json_mode,
                        json!({"ok": true, "current": current, "update_available": false}),
                        format!("当前已是最新版本：{current}"),
                    );
                }
            }
            Ok(0)
        }
        other => Err(CliError::Usage(format!("未知命令：{other}"))),
    }
}
