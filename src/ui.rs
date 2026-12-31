use crate::config;
use crate::fs_watch::ChangeWatcher;
use crate::git::DiffEntry;
use crate::github::UpdateInfo;
use crate::lockprobe;
use crate::model::{
    AppState, CloudWorldInfo, RestoreResult, RetentionMode, RetentionPolicy, Snapshot, WorldInfo,
};
use crate::scanner;
use crate::service::{AppService, WorldScan};
use crate::sync as core_sync;
use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

slint::include_modules!();

type ProgressCallback<'a> = &'a dyn Fn(&str);
type TaskRun = Box<dyn FnOnce(ProgressCallback) -> Result<Outcome, String> + Send>;

struct Task {
    label: String,
    quiet: bool,
    run: TaskRun,
    after: After,
    auto_next: Option<i64>,
    conflict_keys: Vec<String>,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
enum After {
    ReloadWorlds,
    CloudList,
    History(String),
    Restore,
    TestConnection,
    Silent,
}

#[derive(Debug)]
enum Outcome {
    Reload,
    Cloud(Vec<CloudWorldInfo>),
    History {
        key: String,
        rows: Vec<Snapshot>,
    },
    Restore(RestoreResult),
    TestConnection(Option<String>),
    Scan(Vec<WorldScan>),
    AutoCheck {
        scans: Vec<WorldScan>,
        candidates: Vec<WorldInfo>,
        enabled: bool,
        minutes: i64,
    },
    Prune {
        removed: usize,
        kept: usize,
        before_bytes: u64,
        after_bytes: u64,
    },
    PrunePreview {
        policy: RetentionPolicy,
        result: core_sync::PruneResult,
    },
    Verified(core_sync::VerifyReport),
    Gc,
    UpdateCheck(Option<UpdateInfo>),
    UpdateDownloaded {
        info: UpdateInfo,
        path: PathBuf,
    },
    UpdateLaunching,
    Diagnostics(PathBuf),
    RepoCreated(String),
    Diff {
        world: String,
        from: String,
        to: String,
        entries: Vec<DiffEntry>,
    },
}

struct DoneMsg {
    label: String,
    quiet: bool,
    result: Result<Outcome, String>,
    after: After,
    auto_next: Option<i64>,
    conflict_keys: Vec<String>,
}

struct Runtime {
    ui: Rc<AppWindow>,
    svc: AppService,
    task_tx: Sender<Task>,
    queue: RefCell<VecDeque<Task>>,
    logs: RefCell<VecDeque<String>>,
    worlds_data: RefCell<Vec<WorldInfo>>,
    cloud_data: RefCell<Vec<CloudWorldInfo>>,
    history_data: RefCell<Vec<Snapshot>>,
    history_key: RefCell<String>,
    auto_generation: Cell<u64>,
    quitting: Cell<bool>,
    current_cancel: RefCell<Option<Arc<AtomicBool>>>,
    hidden_in_tray: Cell<bool>,
    scan_running: Cell<bool>,
    scan_pending: Cell<bool>,
    pending_prune: RefCell<Option<RetentionPolicy>>,
    pending_update: RefCell<Option<UpdateInfo>>,
    exit_watch: RefCell<HashMap<String, ExitWatch>>,
    warned_missing: RefCell<HashSet<String>>,
    watcher: RefCell<Option<ChangeWatcher>>,
    last_auto_scan: Cell<Instant>,
    force_auto_check: Cell<bool>,
}

#[derive(Default)]
struct ExitWatch {
    was_locked: bool,
    pending_since: Option<Instant>,
    last_sig: Option<String>,
    stable_since: Option<Instant>,
    retry_after: Option<Instant>,
}

thread_local! {
    static RUNTIME: RefCell<Option<Rc<Runtime>>> = const { RefCell::new(None) };
}

fn with_rt<F: FnOnce(&Rc<Runtime>)>(f: F) {
    let rt = RUNTIME.with(|cell| cell.borrow().clone());
    if let Some(rt) = rt {
        f(&rt);
    }
}

fn post_log(message: String) {
    let _ = slint::invoke_from_event_loop(move || {
        with_rt(|rt| append_log(rt, &message));
    });
}

fn post_done(done: DoneMsg) {
    let _ = slint::invoke_from_event_loop(move || {
        with_rt(|rt| handle_done(rt, done));
    });
}

fn accent_color() -> slint::Color {
    slint::Color::from_rgb_u8(0x2B, 0xE7, 0xC7)
}
fn warn_color() -> slint::Color {
    slint::Color::from_rgb_u8(0xE5, 0xB4, 0x5E)
}
fn muted_color() -> slint::Color {
    slint::Color::from_rgb_u8(0x88, 0x92, 0xA3)
}
fn danger_color() -> slint::Color {
    slint::Color::from_rgb_u8(0xFF, 0x5D, 0x7D)
}

fn short_sha(value: &str) -> String {
    value.chars().take(8).collect()
}

fn format_time(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.replace('T', " ").chars().take(16).collect()
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

fn append_log(rt: &Runtime, message: &str) {
    let mut logs = rt.logs.borrow_mut();
    for part in message.lines() {
        logs.push_back(part.to_string());
    }
    while logs.len() > 300 {
        logs.pop_front();
    }
    let keep: Vec<String> = logs.iter().rev().take(4).rev().cloned().collect();
    rt.ui.set_log_text(SharedString::from(keep.join("\n")));
}

fn update_busy_ui(rt: &Runtime) {
    let pending = rt.queue.borrow().len() as i32;
    rt.ui
        .set_pending_count(if rt.ui.get_busy() { pending } else { 0 });
    update_statusbar(rt);
}

fn update_statusbar(rt: &Runtime) {
    let cfg = rt.svc.get_config();
    let state = rt.svc.get_state();
    let last = state
        .last_backup_at
        .unwrap_or_else(|| "从未备份".to_string());
    let world_count = rt.worlds_data.borrow().len();
    let mut text = format!(
        "设备 {}  ·  最近同步：{}  ·  {} 个存档",
        cfg.device_id, last, world_count
    );
    if cfg.auto_backup.enabled {
        text.push_str(&format!(
            "  ·  自动备份：{} 分钟",
            cfg.auto_backup.interval_minutes
        ));
    }
    if rt.ui.get_busy() {
        let label = rt.ui.get_running_label().to_string();
        if !label.is_empty() {
            text.push_str(&format!("  ·  正在：{label}"));
            let pending = rt.ui.get_pending_count();
            if pending > 0 {
                text.push_str(&format!("（队列 {pending} 项）"));
            }
        }
    }
    rt.ui.set_status_left(text.into());
}

fn update_repo_chip(rt: &Runtime) {
    let cfg = rt.svc.get_config();
    let repo = cfg.repo.trim();
    let text = if repo.is_empty() {
        "未配置仓库".to_string()
    } else {
        format!("Git · {repo}")
    };
    rt.ui.set_repo_chip(text.into());
}

fn update_game_status(rt: &Runtime) {
    let pids = rt.svc.game_running();
    if pids.is_empty() {
        rt.ui
            .set_game_status_text("● Minecraft 未运行，可安全备份".into());
        rt.ui.set_game_status_color(accent_color());
    } else {
        let names = pids
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        rt.ui.set_game_status_text(
            format!("● Minecraft 运行中（PID {names}，请退出后备份）").into(),
        );
        rt.ui.set_game_status_color(danger_color());
    }
}

fn hide_dialog(rt: &Runtime) {
    rt.ui.set_dialog_visible(false);
    rt.ui.set_dialog_action("".into());
    rt.ui.set_dialog_payload("".into());
    rt.ui.set_dialog_error("".into());
    rt.ui.set_dialog_input("".into());
    rt.ui.set_dialog_show_input(false);
    rt.ui.set_dialog_show_cancel(false);
}

fn show_info(rt: &Runtime, title: &str, message: &str) {
    rt.ui.set_dialog_title(title.into());
    rt.ui.set_dialog_message(message.into());
    rt.ui.set_dialog_confirm_text("确定".into());
    rt.ui.set_dialog_cancel_text("取消".into());
    rt.ui.set_dialog_show_cancel(false);
    rt.ui.set_dialog_show_input(false);
    rt.ui.set_dialog_input("".into());
    rt.ui.set_dialog_error("".into());
    rt.ui.set_dialog_action("".into());
    rt.ui.set_dialog_payload("".into());
    rt.ui.set_dialog_visible(true);
}

fn show_about(rt: &Runtime) {
    let message = format!(
        "Ludus {} · GPL-3.0-only\n版权所有 © 2026 XJungit 与 Ludus 贡献者\n\n本程序是自由软件，按 GNU GPL v3 发布，不提供任何担保；可依 GPLv3 复制、修改和再分发。\n许可证全文：程序目录的 LICENSE 或 LICENSE.txt\nhttps://github.com/XJungit/ludus/blob/main/LICENSE\n源代码：https://github.com/XJungit/ludus\n\nMinecraft 是 Mojang Studios 的商标，本项目与其无关。",
        config::app_version()
    );
    show_info(rt, "关于 Ludus", &message);
}

fn show_confirm(
    rt: &Runtime,
    title: &str,
    message: &str,
    confirm_text: &str,
    action: &str,
    payload: &str,
) {
    rt.ui.set_dialog_title(title.into());
    rt.ui.set_dialog_message(message.into());
    rt.ui.set_dialog_confirm_text(confirm_text.into());
    rt.ui.set_dialog_cancel_text("取消".into());
    rt.ui.set_dialog_show_cancel(true);
    rt.ui.set_dialog_show_input(false);
    rt.ui.set_dialog_input("".into());
    rt.ui.set_dialog_error("".into());
    rt.ui.set_dialog_action(action.into());
    rt.ui.set_dialog_payload(payload.into());
    rt.ui.set_dialog_visible(true);
}

fn enqueue_task<F>(
    rt: &Rc<Runtime>,
    label: &str,
    quiet: bool,
    after: After,
    auto_next: Option<i64>,
    conflict_keys: Vec<String>,
    run: F,
) where
    F: FnOnce(ProgressCallback) -> Result<Outcome, String> + Send + 'static,
{
    let task = Task {
        label: label.to_string(),
        quiet,
        run: Box::new(run),
        after,
        auto_next,
        conflict_keys,
        cancel: Arc::new(AtomicBool::new(false)),
    };
    rt.queue.borrow_mut().push_back(task);
    if !rt.ui.get_busy() {
        start_next_task(rt);
    } else {
        let count = rt.queue.borrow().len();
        append_log(rt, &format!("已加入队列：{label}（等待 {count} 项）"));
        rt.ui.set_pending_count(count as i32);
        update_statusbar(rt);
    }
}

fn start_next_task(rt: &Rc<Runtime>) {
    let task = rt.queue.borrow_mut().pop_front();
    let Some(task) = task else {
        *rt.current_cancel.borrow_mut() = None;
        rt.ui.set_busy(false);
        rt.ui.set_running_label("".into());
        update_busy_ui(rt);
        return;
    };
    rt.ui.set_busy(true);
    rt.ui.set_running_label(task.label.clone().into());
    *rt.current_cancel.borrow_mut() = Some(task.cancel.clone());
    append_log(rt, &format!("开始：{}", task.label));
    update_busy_ui(rt);
    if rt.task_tx.send(task).is_err() {
        append_log(rt, "后台任务线程不可用");
        *rt.current_cancel.borrow_mut() = None;
        rt.ui.set_busy(false);
        rt.ui.set_running_label("".into());
        update_busy_ui(rt);
    }
}

fn handle_done(rt: &Rc<Runtime>, done: DoneMsg) {
    rt.ui.set_busy(false);
    rt.ui.set_running_label("".into());
    let done_label = done.label.clone();
    *rt.current_cancel.borrow_mut() = None;
    match done.result {
        Ok(outcome) => apply_outcome(rt, outcome, &done_label),
        Err(err) => {
            let cancelled = err == crate::cancel::CANCELLED;
            if cancelled {
                append_log(rt, &format!("已取消：{done_label}"));
            } else {
                append_log(rt, &format!("错误：{err}"));
            }
            if done_label == "扫描存档" {
                rt.scan_running.set(false);
                rt.ui.set_worlds_loading(false);
                if rt.scan_pending.replace(false) {
                    refresh_worlds(rt);
                }
            }
            if done_label == "自动备份检查" {
                let cfg = rt.svc.get_config();
                if cfg.auto_backup.enabled {
                    let minutes = cfg.auto_backup.interval_minutes.clamp(1, 1440) as u64;
                    schedule_auto_after(rt, Duration::from_secs(minutes * 60));
                }
            }
            if done_label == "测试连接" {
                rt.ui
                    .set_connection_status(format!("✗ 连接失败：{err}").into());
            }
            match &done.after {
                After::CloudList => {
                    rt.ui.set_cloud_loading(false);
                    if !cancelled {
                        rt.ui.set_cloud_loaded(false);
                        rt.ui
                            .set_cloud_detail_status("读取失败，请点击「刷新云端」重试".into());
                        rt.ui.set_cloud_detail_status_color(danger_color());
                    }
                }
                After::History(key) if *rt.history_key.borrow() == *key => {
                    rt.ui.set_history_loading(false);
                }
                _ => {}
            }
            if cancelled {
                if !done.quiet {
                    show_info(
                        rt,
                        "任务已取消",
                        "当前任务已在安全点取消。已完成的提交或推送不会被撤回；未提交的临时文件会在下次操作时重新同步。",
                    );
                }
            } else if err.contains("远端仓库已被其他设备更新") && !done.conflict_keys.is_empty()
            {
                let message = format!("{err}\n\n要把本地存档保存为冲突副本（不影响云端主线）吗？");
                show_confirm(
                    rt,
                    "远端仓库已被其他设备更新",
                    &message,
                    "保存冲突副本",
                    "backup_conflict",
                    &done.conflict_keys.join("\n"),
                );
            } else if done.quiet {
                append_log(rt, &format!("后台任务失败：{err}"));
            } else if done_label == "测试连接" {
                show_info(rt, "连接失败", &err);
            } else {
                show_info(rt, "操作失败", &err);
            }
        }
    }
    if done.auto_next.is_some() {
        let cfg = rt.svc.get_config();
        if cfg.auto_backup.enabled {
            let minutes = cfg.auto_backup.interval_minutes.clamp(1, 1440) as u64;
            schedule_auto_after(rt, Duration::from_secs(minutes * 60));
        }
    }
    if !rt.ui.get_busy() && !rt.queue.borrow().is_empty() {
        start_next_task(rt);
    } else {
        update_busy_ui(rt);
    }
}

fn apply_outcome(rt: &Rc<Runtime>, outcome: Outcome, done_label: &str) {
    match outcome {
        Outcome::Reload => {
            refresh_worlds(rt);
            if done_label.starts_with("删除云端") {
                rt.cloud_data.borrow_mut().clear();
                rt.ui.set_cloud_worlds(ModelRc::from(Rc::new(VecModel::from(
                    Vec::<CloudRow>::new(),
                ))));
                rt.ui.set_selected_cloud(-1);
                rt.ui.set_cloud_loaded(false);
                rt.ui.set_cloud_loading(false);
                rt.ui.set_cloud_restore_enabled(false);
                rt.ui.set_cloud_detail_name("未选择".into());
                rt.ui.set_cloud_detail_instance("".into());
                rt.ui.set_cloud_detail_meta("".into());
                rt.ui.set_cloud_detail_status("".into());
                rt.ui.set_cloud_detail_status_color(muted_color());
            }
        }
        Outcome::Cloud(worlds) => {
            rt.ui.set_cloud_loading(false);
            rt.ui.set_cloud_loaded(true);
            let rows: Vec<CloudRow> = worlds
                .iter()
                .map(|c| CloudRow {
                    key: c.key.clone().into(),
                    name: c.name.clone().into(),
                    instance: c.instance.clone().into(),
                    last_text: {
                        let t = format_time(&c.last_backup_at);
                        if t.is_empty() {
                            "—".to_string()
                        } else {
                            t
                        }
                    }
                    .into(),
                    local_text: if c.local_exists {
                        "本地存在".into()
                    } else {
                        "本地缺失".into()
                    },
                    local_exists: c.local_exists,
                    commit_text: short_sha(&c.last_commit).into(),
                })
                .collect();
            let count = worlds.len();
            *rt.cloud_data.borrow_mut() = worlds;
            rt.ui
                .set_cloud_worlds(ModelRc::from(Rc::new(VecModel::from(rows))));
            rt.ui.set_selected_cloud(if count > 0 { 0 } else { -1 });
            update_cloud_detail(rt);
            append_log(rt, &format!("云端存档列表已刷新：{count} 个存档"));
        }
        Outcome::History { key, rows } => {
            if *rt.history_key.borrow() == key {
                rt.ui.set_history_loading(false);
                let count = rows.len();
                publish_history(rt, rows, true);
                if count == 0 {
                    append_log(rt, "暂无云端快照");
                }
            }
        }
        Outcome::Restore(result) => {
            refresh_worlds(rt);
            let name = Path::new(&result.path)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "存档".to_string());
            let message = if let Some(backup) = &result.backup {
                format!("《{name}》已恢复到：\n{}\n\n原存档已自动备份到：\n{backup}\n\n本地存档列表已刷新。", result.path)
            } else {
                format!(
                    "《{name}》已恢复到：\n{}\n\n本地存档列表已刷新。",
                    result.path
                )
            };
            show_info(rt, "恢复完成", &message);
            append_log(rt, &format!("恢复完成：{}", result.path));
            if let Some(backup) = &result.backup {
                append_log(rt, &format!("原存档备份：{backup}"));
            }
        }
        Outcome::TestConnection(head) => match head {
            Some(h) => {
                let repo = rt.ui.get_set_repo().trim().to_string();
                let branch = rt.ui.get_set_branch().trim().to_string();
                let short = short_sha(&h);
                let log_msg = format!("测试连接成功，远端 HEAD：{short}");
                append_log(rt, &log_msg);
                rt.ui.set_connection_status(
                    format!("✓ 连接成功：{repo}（分支 {branch}，远端 HEAD {short}）").into(),
                );
                show_info(
                    rt,
                    "连接成功",
                    &format!("已成功连接 Git 仓库。\n\n仓库：{repo}\n分支：{branch}\n远端 HEAD：{h}\n\n可以点击「保存设置」后再开始备份。"),
                );
            }
            None => {
                let repo = rt.ui.get_set_repo().trim().to_string();
                let branch = rt.ui.get_set_branch().trim().to_string();
                append_log(rt, "测试连接成功，远端仓库为空");
                rt.ui.set_connection_status(
                    format!("✓ 连接成功：{repo}（分支 {branch}，远端仓库为空）").into(),
                );
                show_info(
                    rt,
                    "连接成功",
                    &format!("已成功连接 Git 仓库（远端当前为空）。\n\n仓库：{repo}\n分支：{branch}\n\n首次备份会创建首个提交。"),
                );
            }
        },
        Outcome::Scan(scans) => {
            rt.scan_running.set(false);
            apply_world_scan(rt, &scans, true);
            if rt.scan_pending.replace(false) {
                refresh_worlds(rt);
            }
        }
        Outcome::AutoCheck {
            scans,
            candidates,
            enabled,
            minutes,
        } => {
            apply_world_scan(rt, &scans, false);
            let candidate_total = candidates.len();
            let candidates: Vec<WorldInfo> = candidates
                .into_iter()
                .filter(|w| {
                    let locked = lockprobe::world_in_use(&w.source);
                    if locked {
                        append_log(rt, &format!("自动备份暂跳过：{} 正被游戏占用", w.name));
                    }
                    !locked
                })
                .collect();
            if candidates.is_empty() {
                if candidate_total > 0 {
                    append_log(rt, "自动备份：有变化的存档仍被游戏占用，等待下次检查");
                } else {
                    append_log(rt, "自动备份：检查完成，已同步的存档没有文件变化");
                }
                if enabled {
                    let secs = (minutes.clamp(1, 1440) as u64) * 60;
                    schedule_auto_after(rt, Duration::from_secs(secs));
                }
            } else {
                let names = candidates
                    .iter()
                    .take(4)
                    .map(|w| w.name.clone())
                    .collect::<Vec<_>>()
                    .join("、");
                let more = if candidates.len() > 4 { "…" } else { "" };
                append_log(
                    rt,
                    &format!(
                        "自动备份：发现 {} 个存档有变化（{}{}）",
                        candidates.len(),
                        names,
                        more
                    ),
                );
                let count = candidates.len();
                let keys: Vec<String> = candidates.iter().map(|w| w.key.clone()).collect();
                let auto_next = if enabled { Some(minutes) } else { None };
                let cfg = rt.svc.get_config();
                let worlds2 = candidates;
                enqueue_task(
                    rt,
                    &format!("自动备份（{count} 个）"),
                    true,
                    After::ReloadWorlds,
                    auto_next,
                    keys,
                    move |log| {
                        let svc = AppService;
                        // Per-world session.lock checks already excluded worlds in use.
                        let res = svc.backup(&cfg, &worlds2, false, true, Some(log))?;
                        if res.conflict_copy {
                            log("已保存冲突副本，未覆盖云端主线。");
                        }
                        Ok(Outcome::Reload)
                    },
                );
            }
        }
        Outcome::Prune {
            removed,
            kept,
            before_bytes,
            after_bytes,
        } => {
            clear_cloud_cache(rt);
            *rt.history_data.borrow_mut() = Vec::new();
            rt.ui.set_history_rows(ModelRc::from(Rc::new(VecModel::from(
                Vec::<HistoryRow>::new(),
            ))));
            rt.history_key.borrow_mut().clear();
            rt.ui.set_history_loading(false);
            rt.ui.set_selected_history(-1);
            update_history_detail(rt);
            refresh_worlds(rt);
            load_settings_form(rt);
            update_statusbar(rt);
            let message = if removed == 0 {
                format!(
                    "没有需要清理的快照（保留 {kept} 个）。\n仓库大小：{}",
                    format_size(after_bytes)
                )
            } else {
                format!(
                    "已移除 {removed} 个旧快照，保留 {kept} 个。\n仓库大小：{} → {}",
                    format_size(before_bytes),
                    format_size(after_bytes)
                )
            };
            append_log(rt, &format!("历史清理完成：{message}"));
            show_info(rt, "历史清理完成", &message);
        }
        Outcome::PrunePreview { policy, result } => {
            if result.removed == 0 {
                *rt.pending_prune.borrow_mut() = None;
                show_info(
                    rt,
                    "无需清理",
                    &format!(
                        "按当前保留策略（{}），没有需要删除的快照（保留 {} 个）。",
                        policy.mode.label(),
                        result.kept
                    ),
                );
            } else {
                *rt.pending_prune.borrow_mut() = Some(policy.clone());
                let mut removed_lines = String::new();
                for snap in result.removed_snapshots.iter().take(5) {
                    removed_lines.push_str(&format!(
                        "  {}  {}\n",
                        snap.date,
                        short_commit_message(&snap.message)
                    ));
                }
                let more = if result.removed > 5 { "  …\n" } else { "" };
                let message = format!(
                    "保留策略：{}\n将删除 {} 个快照，保留 {} 个（其中置顶保护 {} 个，永不删除）。\n\n将删除：\n{}{}\n清理会重写本地与远端 Git 历史并强制推送（force-with-lease）；其他设备下次同步可能提示冲突。本地游戏存档不会受影响。\n\n确定清理吗？",
                    policy.mode.label(),
                    result.removed,
                    result.kept,
                    result.protected_kept,
                    removed_lines,
                    more,
                );
                show_confirm(
                    rt,
                    "预览：清理旧历史",
                    &message,
                    "清理并推送",
                    "prune_history",
                    "",
                );
            }
        }
        Outcome::Verified(report) => {
            let mut message = format!(
                "快照：{}\nGit 完整性（fsck）：{}\n校验清单：{} 个世界，{} 个文件\n",
                short_sha(&report.commit),
                if report.fsck_ok { "通过" } else { "失败" },
                report.manifests_checked,
                report.files_checked
            );
            if report.legacy_snapshots > 0 {
                message.push_str("该快照早于校验清单功能，仅完成了 Git 完整性检查。\n");
            }
            if report.ok() {
                message.push_str("\n备份内容与校验清单一致。");
            } else {
                message.push_str("\n发现问题：\n");
                for item in report.mismatches.iter().take(8) {
                    message.push_str(&format!("• {item}\n"));
                }
                if report.mismatches.len() > 8 {
                    message.push_str(&format!("… 另有 {} 项\n", report.mismatches.len() - 8));
                }
            }
            append_log(
                rt,
                &format!(
                    "备份验证：{}",
                    if report.ok() {
                        "通过"
                    } else {
                        "发现问题"
                    }
                ),
            );
            show_info(
                rt,
                if report.ok() {
                    "验证通过"
                } else {
                    "验证发现问题"
                },
                &message,
            );
        }
        Outcome::Gc => {
            load_settings_form(rt);
            let message = format!(
                "本地 Git 对象已整理，仓库当前大小：{}",
                format_size(rt.svc.repo_size())
            );
            append_log(rt, &message);
            show_info(rt, "空间回收完成", &message);
        }
        Outcome::UpdateCheck(info) => match info {
            Some(info) => {
                let current = config::app_version();
                let message = format!(
                        "发现新版本 v{}（当前 v{}）。\n\n安装包：{}（{:.2} MB）\n发布页：{}\n\n下载后会按 GitHub Release 公布的 SHA-256 摘要校验安装包；应用本身尚未做代码签名，运行安装程序时 Windows 可能提示未知发布者。\n\n是否现在下载更新？",
                        info.version,
                        current,
                        info.asset_name,
                        info.size as f64 / (1024.0 * 1024.0),
                        info.html_url
                    );
                *rt.pending_update.borrow_mut() = Some(info);
                show_confirm(
                    rt,
                    "发现新版本",
                    &message,
                    "下载更新",
                    "download_update",
                    "",
                );
            }
            None => {
                show_info(
                    rt,
                    "已是最新版本",
                    &format!("当前版本 v{} 已是最新。", config::app_version()),
                );
            }
        },
        Outcome::UpdateDownloaded { info, path } => {
            let message = format!(
                "v{} 安装包已下载并通过 SHA-256 完整性校验。\n位置：{}\n\n点击「退出并安装」将启动安装程序并退出 Ludus。游戏存档和 Git 仓库不会受影响。",
                info.version,
                path.display()
            );
            append_log(rt, &format!("更新 v{} 已下载并通过校验", info.version));
            show_confirm(
                rt,
                "更新已下载并通过校验",
                &message,
                "退出并安装",
                "install_update",
                &path.to_string_lossy(),
            );
        }
        Outcome::UpdateLaunching => {
            append_log(rt, "更新安装程序已启动，Ludus 即将退出");
            quit_app(rt);
        }
        Outcome::Diagnostics(path) => {
            let message = format!(
                "诊断信息已保存到：\n{}\n\n包含：版本与系统信息、脱敏后的配置、最近日志和存档统计。\n不包含：Token、仓库地址、用户目录或存档绝对路径。\n诊断文件只保存在本机，不会自动上传；反馈问题时可以手动附上。",
                path.display()
            );
            append_log(rt, &format!("诊断信息已导出：{}", path.display()));
            show_info(rt, "诊断信息已导出", &message);
        }
        Outcome::RepoCreated(full) => {
            rt.ui.set_set_repo(full.clone().into());
            let message = format!(
                "已创建私有仓库：{full}\n\n已填入仓库输入框。请点击「保存设置」后再测试连接或开始备份。"
            );
            append_log(rt, &format!("已创建私有仓库：{full}"));
            show_info(rt, "私有仓库已创建", &message);
        }
        Outcome::Diff {
            world,
            from,
            to,
            entries,
        } => {
            let mut message = format!(
                "存档：《{world}》\n对比：{} → {}\n\n",
                short_sha(&from),
                short_sha(&to)
            );
            if entries.is_empty() {
                message.push_str("该存档在这两个快照之间没有文件差异。");
            } else {
                message.push_str(&format!("共 {} 项差异：\n", entries.len()));
                for entry in entries.iter().take(30) {
                    message.push_str(&format!("• [{}] {}\n", entry.status, entry.path));
                }
                if entries.len() > 30 {
                    message.push_str(&format!("… 另有 {} 项\n", entries.len() - 30));
                }
            }
            show_info(rt, "快照差异", message.trim_end());
        }
    }
}

fn world_icon(rt: &Runtime, world: &WorldInfo) -> slint::Image {
    let icon_path = world.source.join("icon.png");
    if icon_path.is_file() {
        // Slint caches decoded images by path + mtime, so refreshes pick up icon changes.
        if let Ok(icon) = slint::Image::load_from_path(&icon_path) {
            return icon;
        }
    }
    rt.ui.get_default_world_icon()
}

/// Warn once per session when a configured root disappears (e.g. a removed USB drive),
/// without dereferencing or pruning any cloud/state entries.
fn warn_missing_roots(rt: &Runtime) {
    let cfg = rt.svc.get_config();
    for root in &cfg.roots {
        let root = root.trim();
        if root.is_empty() {
            continue;
        }
        if Path::new(root).is_dir() {
            rt.warned_missing.borrow_mut().remove(root);
        } else if rt.warned_missing.borrow_mut().insert(root.to_string()) {
            append_log(
                rt,
                &format!("警告：游戏根目录不可用：{root}。若为移动磁盘请重新连接；云端记录不会因此被删除。"),
            );
        }
    }
}

fn world_rows_from_scans(rt: &Runtime, scans: &[WorldScan], state: &AppState) -> Vec<WorldRow> {
    scans
        .iter()
        .map(|scan| {
            let w = &scan.world;
            let sync = rt.svc.sync_state(state, &w.key);
            let (status_text, status_color) = if sync.synced {
                (
                    format!(
                        "已同步  {}",
                        short_sha(sync.commit.as_deref().unwrap_or(""))
                    ),
                    accent_color(),
                )
            } else {
                ("未备份".to_string(), warn_color())
            };
            let modified_text = scan
                .modified
                .map(|t| {
                    chrono::DateTime::<chrono::Local>::from(t)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_else(|| "未知".to_string());
            let last_backup_text = state
                .worlds
                .get(&w.key)
                .map(|info| format_time(&info.last_backup_at))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "从未备份".to_string());
            WorldRow {
                key: w.key.clone().into(),
                icon: world_icon(rt, w),
                name: w.name.clone().into(),
                instance: w.instance.clone().into(),
                size_text: format!("{:.1} MB", scan.size_mb).into(),
                files_text: format!("{}", scan.file_count).into(),
                modified_text: modified_text.into(),
                status_text: status_text.into(),
                status_color,
                path_text: w.source.to_string_lossy().to_string().into(),
                last_backup_text: last_backup_text.into(),
                synced: sync.synced,
            }
        })
        .collect()
}

fn apply_world_scan(rt: &Rc<Runtime>, scans: &[WorldScan], log_done: bool) {
    warn_missing_roots(rt);
    let state = rt.svc.get_state();
    let rows = world_rows_from_scans(rt, scans, &state);
    let worlds: Vec<WorldInfo> = scans.iter().map(|scan| scan.world.clone()).collect();
    let old_selected_key = {
        let old = rt.worlds_data.borrow();
        let idx = rt.ui.get_selected_world();
        if idx >= 0 {
            old.get(idx as usize).map(|w| w.key.clone())
        } else {
            None
        }
    };
    let new_index = old_selected_key
        .as_deref()
        .and_then(|key| worlds.iter().position(|w| w.key == key))
        .map(|i| i as i32)
        .unwrap_or_else(|| if worlds.is_empty() { -1 } else { 0 });
    *rt.worlds_data.borrow_mut() = worlds;
    rt.ui
        .set_worlds(ModelRc::from(Rc::new(VecModel::from(rows))));
    rt.ui.set_selected_world(new_index);
    update_world_detail(rt);
    update_repo_chip(rt);
    update_statusbar(rt);
    sync_cloud_local_status(rt);
    ensure_history_selection(rt);
    rt.ui.set_worlds_loading(false);
    if log_done {
        append_log(rt, &format!("存档扫描完成：{} 个存档", scans.len()));
    }
}

/// Refresh archive statistics on the worker thread. Old rows stay visible until the
/// scan finishes; rapid refresh requests are coalesced.
fn refresh_worlds(rt: &Rc<Runtime>) {
    if rt.quitting.get() {
        return;
    }
    if rt.scan_running.get() {
        rt.scan_pending.set(true);
        return;
    }
    rt.scan_running.set(true);
    rt.ui.set_worlds_loading(true);
    enqueue_task(
        rt,
        "扫描存档",
        true,
        After::ReloadWorlds,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let cfg = svc.get_config();
            log("正在扫描本地存档...");
            let scans = svc.scan_worlds(&cfg);
            Ok(Outcome::Scan(scans))
        },
    );
}

fn sync_cloud_local_status(rt: &Rc<Runtime>) {
    if !rt.ui.get_cloud_loaded() {
        return;
    }
    let local_keys: HashSet<String> = rt
        .worlds_data
        .borrow()
        .iter()
        .map(|w| w.key.clone())
        .collect();
    let old_selected = rt.ui.get_selected_cloud();
    let old_selected_key = {
        let cloud = rt.cloud_data.borrow();
        if old_selected >= 0 {
            cloud.get(old_selected as usize).map(|c| c.key.clone())
        } else {
            None
        }
    };
    let mut cloud = rt.cloud_data.borrow_mut();
    let mut changed = false;
    for c in cloud.iter_mut() {
        let exists = local_keys.contains(&c.key);
        if c.local_exists != exists {
            c.local_exists = exists;
            changed = true;
        }
    }
    if changed {
        let rows: Vec<CloudRow> = cloud
            .iter()
            .map(|c| CloudRow {
                key: c.key.clone().into(),
                name: c.name.clone().into(),
                instance: c.instance.clone().into(),
                last_text: {
                    let t = format_time(&c.last_backup_at);
                    if t.is_empty() {
                        "—".to_string()
                    } else {
                        t
                    }
                }
                .into(),
                local_text: if c.local_exists {
                    "本地存在".into()
                } else {
                    "本地缺失".into()
                },
                local_exists: c.local_exists,
                commit_text: short_sha(&c.last_commit).into(),
            })
            .collect();
        let new_selected = old_selected_key
            .as_deref()
            .and_then(|key| cloud.iter().position(|c| c.key == key))
            .map(|i| i as i32)
            .unwrap_or_else(|| if cloud.is_empty() { -1 } else { 0 });
        drop(cloud);
        rt.ui
            .set_cloud_worlds(ModelRc::from(Rc::new(VecModel::from(rows))));
        rt.ui.set_selected_cloud(new_selected);
        update_cloud_detail(rt);
    }
}

fn update_world_detail(rt: &Runtime) {
    let idx = rt.ui.get_selected_world();
    let model = rt.ui.get_worlds();
    let row = if idx >= 0 {
        model.row_data(idx as usize)
    } else {
        None
    };
    match row {
        Some(row) => {
            rt.ui.set_detail_icon(row.icon.clone());
            rt.ui.set_detail_name(row.name.clone());
            rt.ui.set_detail_instance(row.instance.clone());
            let meta = format!(
                "大小：{} / {} 个文件\n存档修改时间：{}\n最近备份时间：{}\n本地路径：\n{}",
                row.size_text,
                row.files_text,
                row.modified_text,
                row.last_backup_text,
                row.path_text
            );
            rt.ui.set_detail_meta(meta.into());
            rt.ui.set_detail_status(row.status_text.clone());
            rt.ui.set_detail_status_color(row.status_color);
            rt.ui.set_detail_delete_enabled(row.synced);
            rt.ui.set_detail_backup_enabled(true);
        }
        None => {
            rt.ui.set_detail_icon(rt.ui.get_default_world_icon());
            rt.ui.set_detail_name("未选择存档".into());
            rt.ui.set_detail_instance("".into());
            rt.ui.set_detail_meta("".into());
            rt.ui.set_detail_status("".into());
            rt.ui.set_detail_status_color(muted_color());
            rt.ui.set_detail_delete_enabled(false);
            rt.ui.set_detail_backup_enabled(false);
        }
    }
}

fn update_cloud_detail(rt: &Runtime) {
    let idx = rt.ui.get_selected_cloud();
    let data = rt.cloud_data.borrow();
    let item = if idx >= 0 {
        data.get(idx as usize).cloned()
    } else {
        None
    };
    match item {
        Some(c) => {
            let last = {
                let t = format_time(&c.last_backup_at);
                if t.is_empty() {
                    "未知".to_string()
                } else {
                    t
                }
            };
            rt.ui.set_cloud_detail_name(c.name.clone().into());
            rt.ui.set_cloud_detail_instance(c.instance.clone().into());
            let meta = format!(
                "最近备份：{}\n最新快照：{}\n本地状态：{}\n恢复目录：\n{}",
                last,
                short_sha(&c.last_commit),
                if c.local_exists {
                    "本地存在"
                } else {
                    "本地缺失"
                },
                c.target_parent
            );
            rt.ui.set_cloud_detail_meta(meta.into());
            if c.local_exists {
                rt.ui
                    .set_cloud_detail_status("本地存在；可另存为新目录".into());
                rt.ui.set_cloud_detail_status_color(accent_color());
            } else {
                rt.ui
                    .set_cloud_detail_status("本地缺失：可从云端直接恢复到原位置".into());
                rt.ui.set_cloud_detail_status_color(warn_color());
            }
            rt.ui.set_cloud_restore_enabled(!rt.ui.get_cloud_loading());
        }
        None => {
            rt.ui.set_cloud_detail_name("未选择".into());
            rt.ui.set_cloud_detail_instance("".into());
            rt.ui.set_cloud_detail_meta("".into());
            rt.ui.set_cloud_detail_status("".into());
            rt.ui.set_cloud_detail_status_color(muted_color());
            rt.ui.set_cloud_restore_enabled(false);
        }
    }
}

fn short_commit_message(message: &str) -> String {
    let cleaned = message.lines().next().unwrap_or(message).trim();
    if cleaned.chars().count() > 42 {
        let mut short: String = cleaned.chars().take(42).collect();
        short.push('…');
        short
    } else {
        cleaned.to_string()
    }
}

fn history_ui_rows(rows: &[Snapshot]) -> Vec<HistoryRow> {
    rows.iter()
        .map(|r| HistoryRow {
            sha: r.sha.clone().into(),
            date: r.date.clone().into(),
            message: r.message.clone().into(),
            note: r.note.clone().into(),
            protected: r.protected,
        })
        .collect()
}

/// Re-render the snapshot list, preserving the selection unless asked to reset it.
fn publish_history(rt: &Runtime, rows: Vec<Snapshot>, reset_selection: bool) {
    let ui_rows = history_ui_rows(&rows);
    let count = rows.len();
    *rt.history_data.borrow_mut() = rows;
    rt.ui
        .set_history_rows(ModelRc::from(Rc::new(VecModel::from(ui_rows))));
    let current = rt.ui.get_selected_history();
    if reset_selection || current < 0 || current as usize >= count {
        rt.ui.set_selected_history(if count > 0 { 0 } else { -1 });
    }
    update_history_detail(rt);
}

fn update_history_detail(rt: &Runtime) {
    let idx = rt.ui.get_selected_history();
    let rows = rt.history_data.borrow();
    let row = if idx >= 0 {
        rows.get(idx as usize).cloned()
    } else {
        None
    };
    match row {
        Some(r) => {
            let note = if r.note.trim().is_empty() {
                "（无）"
            } else {
                r.note.trim()
            };
            let meta = format!(
                "快照：{}\n日期：{}\n说明：{}\n保护：{}\n备注：{}",
                r.sha,
                r.date,
                r.message,
                if r.protected {
                    "已保护（清理时永不删除）"
                } else {
                    "未保护"
                },
                note
            );
            rt.ui.set_history_detail_meta(meta.into());
            rt.ui
                .set_history_detail_status("将使用该快照恢复；替换前会自动备份当前存档。".into());
            rt.ui.set_history_restore_enabled(true);
            rt.ui.set_history_protect_label(
                if r.protected {
                    "取消保护"
                } else {
                    "保护此快照"
                }
                .into(),
            );
        }
        None => {
            rt.ui.set_history_protect_label("保护此快照".into());
            rt.ui.set_history_detail_meta("选择一条快照".into());
            rt.ui
                .set_history_detail_status("从左侧选择存档，再在中间选择快照".into());
            rt.ui.set_history_restore_enabled(false);
        }
    }
}

fn ensure_history_selection(rt: &Runtime) {
    let count = rt.worlds_data.borrow().len() as i32;
    let mut idx = rt.ui.get_history_world_index();
    if count == 0 {
        idx = -1;
    } else if idx < 0 || idx >= count {
        let sel = rt.ui.get_selected_world();
        idx = if sel >= 0 && sel < count { sel } else { 0 };
    }
    rt.ui.set_history_world_index(idx);
    if idx < 0 {
        *rt.history_key.borrow_mut() = String::new();
        rt.history_data.borrow_mut().clear();
        rt.ui.set_history_rows(ModelRc::from(Rc::new(VecModel::from(
            Vec::<HistoryRow>::new(),
        ))));
        rt.ui.set_history_loading(false);
        rt.ui.set_selected_history(-1);
        update_history_detail(rt);
    }
}

fn world_by_index(rt: &Runtime, index: i32) -> Option<WorldInfo> {
    if index < 0 {
        return None;
    }
    rt.worlds_data.borrow().get(index as usize).cloned()
}

fn selected_world(rt: &Runtime) -> Option<WorldInfo> {
    let idx = rt.ui.get_selected_world();
    world_by_index(rt, idx)
}

fn worlds_from_keys(rt: &Runtime, payload: &str) -> Vec<WorldInfo> {
    let keys: HashSet<String> = payload
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    rt.worlds_data
        .borrow()
        .iter()
        .filter(|w| keys.contains(&w.key))
        .cloned()
        .collect()
}

fn enqueue_backup_worlds(
    rt: &Rc<Runtime>,
    worlds: Vec<WorldInfo>,
    force: bool,
    conflict_copy: bool,
) {
    if worlds.is_empty() {
        return;
    }
    let cfg = rt.svc.get_config();
    let label = if conflict_copy {
        format!("保存冲突副本（{} 个）", worlds.len())
    } else if worlds.len() == 1 {
        format!("备份 {}", worlds[0].name)
    } else {
        format!("备份全部（{} 个存档）", worlds.len())
    };
    let keys: Vec<String> = worlds.iter().map(|w| w.key.clone()).collect();
    enqueue_task(
        rt,
        &label,
        false,
        After::ReloadWorlds,
        None,
        keys,
        move |log| {
            let svc = AppService;
            let res = svc.backup(&cfg, &worlds, conflict_copy, force, Some(log))?;
            if res.conflict_copy {
                log("已保存冲突副本，未覆盖云端主线。");
            }
            Ok(Outcome::Reload)
        },
    );
}

fn request_backup(rt: &Rc<Runtime>, worlds: Vec<WorldInfo>) {
    if worlds.is_empty() {
        return;
    }
    let cfg = rt.svc.get_config();
    if cfg.repo.trim().is_empty() {
        show_info(rt, "未配置", "请先在「设置」中填写 Git 仓库");
        rt.ui.set_view(4);
        load_settings_form(rt);
        return;
    }
    let pids = rt.svc.game_running();
    if !pids.is_empty() {
        let pid_text = pids
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let keys: Vec<String> = worlds.iter().map(|w| w.key.clone()).collect();
        let message = format!("检测到 Minecraft（javaw.exe PID {pid_text}）。建议退出后备份以避免坏档。\n仍要强制继续吗？");
        show_confirm(
            rt,
            "游戏仍在运行",
            &message,
            "仍要备份",
            "backup_force",
            &keys.join("\n"),
        );
        return;
    }
    enqueue_backup_worlds(rt, worlds, false, false);
}

fn enqueue_cloud_restore(rt: &Rc<Runtime>, cloud: CloudWorldInfo) {
    let cfg = rt.svc.get_config();
    let label = format!("从云端恢复：{}", cloud.name);
    enqueue_task(
        rt,
        &label,
        false,
        After::Restore,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let res = svc.restore_cloud_world(&cfg, &cloud, Some(log))?;
            log(&format!("恢复完成：{}", res.path));
            Ok(Outcome::Restore(res))
        },
    );
}

fn load_cloud_worlds(rt: &Rc<Runtime>) {
    let cfg = rt.svc.get_config();
    if cfg.repo.trim().is_empty() {
        show_info(rt, "未配置", "请先在「设置」中填写 Git 仓库");
        rt.ui.set_view(4);
        load_settings_form(rt);
        return;
    }
    if rt.ui.get_cloud_loading() {
        return;
    }
    rt.ui.set_cloud_loading(true);
    rt.ui.set_cloud_loaded(false);
    rt.ui.set_cloud_restore_enabled(false);
    rt.ui.set_selected_cloud(-1);
    rt.ui.set_cloud_detail_name("正在读取云端存档...".into());
    rt.ui.set_cloud_detail_instance("".into());
    rt.ui.set_cloud_detail_meta("".into());
    rt.ui.set_cloud_detail_status("".into());
    rt.ui.set_cloud_detail_status_color(muted_color());
    rt.cloud_data.borrow_mut().clear();
    rt.ui.set_cloud_worlds(ModelRc::from(Rc::new(VecModel::from(
        Vec::<CloudRow>::new(),
    ))));
    enqueue_task(
        rt,
        "读取云端存档",
        false,
        After::CloudList,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let worlds = svc.list_cloud_worlds(&cfg, Some(log))?;
            Ok(Outcome::Cloud(worlds))
        },
    );
}

fn load_history_for_index(rt: &Rc<Runtime>, index: i32) {
    let Some(world) = world_by_index(rt, index) else {
        return;
    };
    let key = world.key.clone();
    *rt.history_key.borrow_mut() = key.clone();
    rt.ui.set_history_loading(true);
    rt.ui.set_selected_history(-1);
    rt.ui.set_history_restore_enabled(false);
    rt.history_data.borrow_mut().clear();
    rt.ui.set_history_rows(ModelRc::from(Rc::new(VecModel::from(
        Vec::<HistoryRow>::new(),
    ))));
    update_history_detail(rt);
    let cfg = rt.svc.get_config();
    let task_key = key.clone();
    enqueue_task(
        rt,
        "读取历史快照",
        false,
        After::History(key),
        None,
        vec![],
        move |_log| {
            let svc = AppService;
            let rows = svc.history(&cfg, &world, 30)?;
            Ok(Outcome::History {
                key: task_key,
                rows,
            })
        },
    );
}

fn schedule_auto_after(rt: &Rc<Runtime>, duration: Duration) {
    let generation = rt.auto_generation.get().wrapping_add(1);
    rt.auto_generation.set(generation);
    Timer::single_shot(duration, move || {
        with_rt(|rt| {
            if rt.quitting.get() {
                return;
            }
            if rt.auto_generation.get() == generation {
                run_auto_tick(rt, false);
            }
        });
    });
}

fn init_watcher(rt: &Runtime) {
    let cfg = rt.svc.get_config();
    let roots = rt.svc.effective_roots(&cfg);
    let watcher = ChangeWatcher::new(&roots);
    *rt.watcher.borrow_mut() = watcher;
}

fn schedule_auto_from_config(rt: &Rc<Runtime>) {
    let cfg = rt.svc.get_config();
    if cfg.auto_backup.enabled {
        let minutes = cfg.auto_backup.interval_minutes.clamp(1, 1440) as u64;
        schedule_auto_after(rt, Duration::from_secs(minutes * 60));
    } else {
        rt.auto_generation
            .set(rt.auto_generation.get().wrapping_add(1));
    }
}

fn run_auto_tick(rt: &Rc<Runtime>, manual: bool) {
    rt.auto_generation
        .set(rt.auto_generation.get().wrapping_add(1));
    let cfg = rt.svc.get_config();
    let enabled = cfg.auto_backup.enabled;
    let minutes = cfg.auto_backup.interval_minutes.clamp(1, 1440);
    if !manual && !enabled {
        return;
    }
    if cfg.repo.trim().is_empty() {
        append_log(rt, "自动备份跳过：尚未配置 Git 仓库");
        if enabled {
            schedule_auto_after(rt, Duration::from_secs((minutes as u64) * 60));
        }
        return;
    }
    if rt.ui.get_busy() || !rt.queue.borrow().is_empty() {
        append_log(rt, "自动备份延后：当前有任务尚未完成，稍后重试");
        if enabled {
            schedule_auto_after(rt, Duration::from_secs(30));
        }
        return;
    }
    let force_check = rt.force_auto_check.replace(false);
    let dirty = rt
        .watcher
        .borrow()
        .as_ref()
        .map(|w| w.take_dirty())
        .unwrap_or(true);
    let fallback_due = rt.last_auto_scan.get().elapsed() >= Duration::from_secs(600);
    if !manual && !force_check && !dirty && !fallback_due {
        append_log(rt, "自动备份：文件没有变化，本轮跳过扫描");
        if enabled {
            schedule_auto_after(rt, Duration::from_secs((minutes as u64) * 60));
        }
        return;
    }
    rt.last_auto_scan.set(Instant::now());
    append_log(rt, "自动备份：正在检查存档变化...");
    let cfg_scan = cfg.clone();
    enqueue_task(
        rt,
        "自动备份检查",
        true,
        After::ReloadWorlds,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            log("正在扫描本地存档并计算内容指纹...");
            let scans = svc.scan_worlds(&cfg_scan);
            let mut state = svc.get_state();
            if svc.migrate_fingerprints(&mut state, &scans) {
                config::save_state(&state)?;
            }
            let candidates = svc.auto_backup_candidates_from_scans(&scans, &state);
            Ok(Outcome::AutoCheck {
                scans,
                candidates,
                enabled,
                minutes,
            })
        },
    );
}

/// Poll Minecraft's session.lock once per second. When a world that was locked becomes
/// unlocked, wait for 3 seconds without file changes (max 45s wait, then retry after 1 min)
/// before requesting an auto-backup. This mirrors SaveState's quiet-period rule.
fn supervise_exit_backups(rt: &Rc<Runtime>) {
    let cfg = rt.svc.get_config();
    if !cfg.auto_backup.enabled || !cfg.auto_backup.backup_on_exit {
        rt.exit_watch.borrow_mut().clear();
        return;
    }
    let now = Instant::now();
    let worlds: Vec<WorldInfo> = rt.worlds_data.borrow().clone();
    let mut watch = rt.exit_watch.borrow_mut();
    let mut triggered: Vec<String> = Vec::new();
    for world in &worlds {
        let state = watch.entry(world.key.clone()).or_default();
        if lockprobe::world_in_use(&world.source) {
            state.was_locked = true;
            state.pending_since = None;
            state.last_sig = None;
            state.stable_since = None;
            state.retry_after = None;
            continue;
        }
        if state.was_locked {
            state.was_locked = false;
            state.pending_since = Some(now);
            state.last_sig = None;
            state.stable_since = None;
        }
        if let Some(retry) = state.retry_after {
            if now < retry {
                continue;
            }
            state.retry_after = None;
            state.pending_since = Some(now);
            state.last_sig = None;
            state.stable_since = None;
        }
        let Some(pending_since) = state.pending_since else {
            continue;
        };
        if now.duration_since(pending_since) > Duration::from_secs(45) {
            state.retry_after = Some(now + Duration::from_secs(60));
            state.pending_since = None;
            state.last_sig = None;
            state.stable_since = None;
            append_log(
                rt,
                &format!(
                    "退出备份延后：{} 在 45 秒内仍有文件变化，1 分钟后重试",
                    world.name
                ),
            );
            continue;
        }
        // The world may have been reopened while we were waiting for it to settle.
        if lockprobe::world_in_use(&world.source) {
            state.was_locked = true;
            state.pending_since = None;
            continue;
        }
        let sig = scanner::world_stat_signature(&world.source);
        if state.last_sig.as_deref() != Some(sig.as_str()) {
            state.last_sig = Some(sig);
            state.stable_since = Some(now);
        }
        let stable = state
            .stable_since
            .map(|t| now.duration_since(t) >= Duration::from_secs(3))
            .unwrap_or(false);
        if stable {
            state.pending_since = None;
            state.last_sig = None;
            state.stable_since = None;
            triggered.push(world.name.clone());
        }
    }
    drop(watch);
    if !triggered.is_empty() {
        rt.force_auto_check.set(true);
        append_log(
            rt,
            &format!(
                "退出备份：{} 已关闭并静默 3 秒，开始检查变化",
                triggered.join("、")
            ),
        );
        run_auto_tick(rt, false);
    }
}

fn load_settings_form(rt: &Runtime) {
    let cfg = rt.svc.get_config();
    rt.ui.set_connection_status("".into());
    rt.ui.set_set_repo(cfg.repo.clone().into());
    rt.ui.set_set_branch(cfg.branch.clone().into());
    rt.ui.set_set_token("".into());
    rt.ui.set_set_new_root("".into());
    let roots: Vec<SharedString> = cfg
        .roots
        .iter()
        .map(|r| SharedString::from(r.clone()))
        .collect();
    rt.ui
        .set_set_roots(ModelRc::from(Rc::new(VecModel::from(roots))));
    rt.ui.set_set_auto_enabled(cfg.auto_backup.enabled);
    rt.ui
        .set_set_auto_interval(cfg.auto_backup.interval_minutes.to_string().into());
    rt.ui.set_set_auto_exit(cfg.auto_backup.backup_on_exit);
    rt.ui.set_set_retention_mode(match cfg.retention.mode {
        RetentionMode::Fixed => 0,
        RetentionMode::Daily => 1,
        RetentionMode::Gfs => 2,
        RetentionMode::All => 3,
    });
    rt.ui
        .set_set_history_keep(cfg.retention.keep.to_string().into());
    rt.ui
        .set_set_retention_daily(cfg.retention.daily.to_string().into());
    rt.ui
        .set_set_retention_weekly(cfg.retention.weekly.to_string().into());
    rt.ui
        .set_set_retention_monthly(cfg.retention.monthly.to_string().into());
    rt.ui.set_set_close_to_tray(cfg.close_to_tray);
    let status = format!(
        "Token 状态：{}  ·  使用 Windows DPAPI 加密保存在本机，不会写入 Git 仓库。",
        rt.svc.mask_token(&cfg)
    );
    rt.ui.set_set_token_status(status.into());
    rt.ui
        .set_repo_size_text(format!("仓库大小：{}", format_size(rt.svc.repo_size())).into());
}

/// Map a dropped folder to the game root that actually contains `saves/`-style layouts.
fn dropped_root_for(path: &Path) -> PathBuf {
    let dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().unwrap_or(path).to_path_buf()
    };
    // An instance folder (Prism/CurseForge style): use its inner .minecraft as the root.
    if dir.join(".minecraft").join("saves").is_dir() {
        return dir.join(".minecraft");
    }
    // Dropping an `instances`, `profiles` or `versions` folder means its launcher root.
    if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
        if ["instances", "profiles", "versions"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
        {
            if let Some(parent) = dir.parent() {
                return parent.to_path_buf();
            }
        }
    }
    let is_world = dir.join("level.dat").is_file();
    let is_saves = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("saves"))
        .unwrap_or(false);
    if is_world || is_saves {
        let mut fallback: Option<PathBuf> = None;
        for ancestor in dir.ancestors().skip(1).take(8) {
            if ancestor
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(".minecraft"))
                .unwrap_or(false)
            {
                return ancestor.to_path_buf();
            }
            if ancestor.join("instances").is_dir()
                || ancestor.join("profiles").is_dir()
                || ancestor.join("versions").is_dir()
            {
                return ancestor.to_path_buf();
            }
            if fallback.is_none() && ancestor.join("saves").is_dir() {
                fallback = Some(ancestor.to_path_buf());
            }
        }
        if let Some(found) = fallback {
            return found;
        }
        if let Some(parent) = dir.parent() {
            return parent.to_path_buf();
        }
    }
    dir
}

fn add_root_to_form(rt: &Runtime, path: &str) {
    let path = path.trim();
    if path.is_empty() {
        return;
    }
    let model = rt.ui.get_set_roots();
    let mut roots: Vec<String> = (0..model.row_count())
        .filter_map(|i| model.row_data(i))
        .map(|s| s.to_string())
        .collect();
    if !roots
        .iter()
        .any(|r| r.to_lowercase() == path.to_lowercase())
    {
        roots.push(path.to_string());
    }
    let items: Vec<SharedString> = roots.into_iter().map(SharedString::from).collect();
    rt.ui
        .set_set_roots(ModelRc::from(Rc::new(VecModel::from(items))));
    rt.ui.set_set_new_root("".into());
}

fn clear_cloud_cache(rt: &Runtime) {
    rt.ui.set_cloud_loaded(false);
    rt.ui.set_cloud_loading(false);
    rt.cloud_data.borrow_mut().clear();
    rt.ui.set_cloud_worlds(ModelRc::from(Rc::new(VecModel::from(
        Vec::<CloudRow>::new(),
    ))));
    rt.ui.set_selected_cloud(-1);
    rt.ui.set_cloud_restore_enabled(false);
    rt.ui.set_cloud_detail_name("未选择".into());
    rt.ui.set_cloud_detail_instance("".into());
    rt.ui.set_cloud_detail_meta("".into());
    rt.ui.set_cloud_detail_status("".into());
    rt.ui.set_cloud_detail_status_color(muted_color());
}

fn show_from_tray(rt: &Rc<Runtime>) {
    let _ = rt.ui.show();
    rt.hidden_in_tray.set(false);
    update_game_status(rt);
}

fn quit_app(rt: &Rc<Runtime>) {
    rt.quitting.set(true);
    rt.auto_generation
        .set(rt.auto_generation.get().wrapping_add(1));
    let _ = slint::quit_event_loop();
}

/// Cancel queued work immediately and ask the running task to stop at its next safe point.
fn cancel_current_task(rt: &Rc<Runtime>) {
    let queued = rt.queue.borrow().len();
    if queued > 0 {
        rt.queue.borrow_mut().clear();
    }
    let running = if rt.ui.get_busy() {
        if let Some(flag) = rt.current_cancel.borrow().as_ref() {
            flag.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    } else {
        false
    };
    if running {
        append_log(
            rt,
            &format!("正在取消当前任务…（已清除 {queued} 项排队任务）"),
        );
    } else if queued > 0 {
        append_log(rt, &format!("已清除 {queued} 项排队任务"));
    }
    if queued > 0 {
        update_busy_ui(rt);
    }
}

fn wire_callbacks(rt: &Rc<Runtime>) {
    let ui = rt.ui.clone();

    {
        let rt = rt.clone();
        ui.on_show_about(move || {
            show_about(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_cancel_task(move || {
            cancel_current_task(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_nav(move |view| match view {
            2 => {
                let cfg = rt.svc.get_config();
                if cfg.repo.trim().is_empty() {
                    show_info(&rt, "未配置", "请先在「设置」中填写 Git 仓库");
                    rt.ui.set_view(4);
                    load_settings_form(&rt);
                    return;
                }
                rt.ui.set_view(2);
                if !rt.ui.get_cloud_loaded() && !rt.ui.get_cloud_loading() {
                    load_cloud_worlds(&rt);
                } else {
                    update_cloud_detail(&rt);
                }
            }
            3 => {
                rt.ui.set_view(3);
                ensure_history_selection(&rt);
                let idx = rt.ui.get_history_world_index();
                if idx >= 0 {
                    load_history_for_index(&rt, idx);
                }
            }
            4 => {
                rt.ui.set_view(4);
                load_settings_form(&rt);
            }
            _ => {
                rt.ui.set_view(view);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_refresh_worlds(move || {
            refresh_worlds(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_select_world(move |idx| {
            if idx >= 0 && (idx as usize) < rt.worlds_data.borrow().len() {
                rt.ui.set_selected_world(idx);
                update_world_detail(&rt);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_backup_all(move || {
            let worlds = rt.worlds_data.borrow().clone();
            request_backup(&rt, worlds);
        });
    }
    {
        let rt = rt.clone();
        ui.on_backup_selected(move || {
            if let Some(w) = selected_world(&rt) {
                request_backup(&rt, vec![w]);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_open_folder(move || {
            if let Some(w) = selected_world(&rt) {
                if w.source.is_dir() {
                    let _ = std::process::Command::new("explorer")
                        .arg(&w.source)
                        .spawn();
                }
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_go_history(move || {
            rt.ui.set_view(3);
            ensure_history_selection(&rt);
            let idx = rt.ui.get_history_world_index();
            if idx >= 0 {
                load_history_for_index(&rt, idx);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_delete_cloud(move || {
            let Some(w) = selected_world(&rt) else { return; };
            let state = rt.svc.get_state();
            if !rt.svc.sync_state(&state, &w.key).synced {
                return;
            }
            let cfg = rt.svc.get_config();
            let message = format!(
                "将删除《{}》在 Git 仓库 {} 中的云端副本。\n\n• 本地存档不会被删除\n• Git 历史中仍可能留存旧快照，可通过历史恢复\n\n确定要继续吗？",
                w.name, cfg.repo
            );
            show_confirm(&rt, "删除云端存档 · 第 1 步确认", &message, "继续", "delete_cloud_step1", &w.key);
        });
    }
    {
        let rt = rt.clone();
        ui.on_refresh_cloud(move || {
            load_cloud_worlds(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_select_cloud(move |idx| {
            if rt.ui.get_cloud_loading() {
                return;
            }
            if idx >= 0 && (idx as usize) < rt.cloud_data.borrow().len() {
                rt.ui.set_selected_cloud(idx);
                update_cloud_detail(&rt);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_restore_cloud(move || {
            let idx = rt.ui.get_selected_cloud();
            let cloud = if idx >= 0 { rt.cloud_data.borrow().get(idx as usize).cloned() } else { None };
            let Some(c) = cloud else { return; };
            let message = format!(
                "将从云端最新快照恢复《{}》。\n\n恢复目录：{}\n本地原目录不存在时会直接恢复回原位置；若已存在则另存为 _restored_时间 的目录，不会覆盖现有存档。\n\n确定继续吗？",
                c.name, c.target_parent
            );
            show_confirm(&rt, "从云端恢复到本地", &message, "恢复", "restore_cloud", &c.key);
        });
    }
    {
        let rt = rt.clone();
        ui.on_select_history_world(move |idx| {
            if idx < 0 || (idx as usize) >= rt.worlds_data.borrow().len() {
                return;
            }
            rt.ui.set_history_world_index(idx);
            load_history_for_index(&rt, idx);
        });
    }
    {
        let rt = rt.clone();
        ui.on_select_history(move |idx| {
            if idx >= 0 && (idx as usize) < rt.history_data.borrow().len() {
                rt.ui.set_selected_history(idx);
                update_history_detail(&rt);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_refresh_history(move || {
            let idx = rt.ui.get_history_world_index();
            if idx >= 0 {
                load_history_for_index(&rt, idx);
            }
        });
    }
    {
        let rt = rt.clone();
        ui.on_restore_history_copy(move || {
            enqueue_history_restore(&rt, false);
        });
    }
    {
        let rt = rt.clone();
        ui.on_restore_history_replace(move || {
            enqueue_history_restore(&rt, true);
        });
    }
    {
        let rt = rt.clone();
        ui.on_hide_to_tray(move || {
            append_log(
                &rt,
                "已隐藏到托盘后台；自动备份会继续运行，右键托盘图标可退出。",
            );
            rt.hidden_in_tray.set(true);
            let _ = rt.ui.hide();
        });
    }
    {
        ui.on_browse_root(move || {
            let _ = std::thread::Builder::new()
                .name("ludus-folder".into())
                .spawn(|| {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title("选择 .minecraft 或包含 saves/versions 的游戏根目录")
                        .pick_folder()
                    {
                        let path = dir.to_string_lossy().to_string();
                        let _ = slint::invoke_from_event_loop(move || {
                            with_rt(|rt| add_root_to_form(rt, &path));
                        });
                    }
                });
        });
    }
    {
        let rt = rt.clone();
        ui.on_add_root(move || {
            let path = rt.ui.get_set_new_root().to_string();
            add_root_to_form(&rt, &path);
        });
    }
    {
        let rt = rt.clone();
        ui.on_remove_root(move |idx| {
            let model = rt.ui.get_set_roots();
            let mut roots: Vec<String> = (0..model.row_count())
                .filter_map(|i| model.row_data(i))
                .map(|s| s.to_string())
                .collect();
            if idx >= 0 && (idx as usize) < roots.len() {
                roots.remove(idx as usize);
            }
            let items: Vec<SharedString> = roots.into_iter().map(SharedString::from).collect();
            rt.ui
                .set_set_roots(ModelRc::from(Rc::new(VecModel::from(items))));
        });
    }
    {
        let rt = rt.clone();
        ui.on_save_settings(move || {
            save_settings(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_test_connection(move || {
            test_connection(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_prune_history(move || {
            request_prune_history(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_gc_repo(move || {
            request_gc_local(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_verify_backup(move || {
            request_verify_backup(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_create_repo(move || {
            request_create_repo(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_check_update(move || {
            request_check_update(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_export_diagnostics(move || {
            request_export_diagnostics(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_diff_history(move || {
            request_diff_history(&rt);
        });
    }
    {
        ui.on_can_drop_files(|data| data.has_file_paths());
    }
    {
        let rt = rt.clone();
        ui.on_drop_files(move |data| {
            let Ok(paths) = data.file_paths() else {
                show_info(
                    &rt,
                    "无法读取拖放内容",
                    "未能读取拖放的文件路径，请重试或使用「浏览添加目录」。",
                );
                return;
            };
            let mut added: Vec<String> = Vec::new();
            for path in paths {
                let root = dropped_root_for(path);
                if root.is_dir() {
                    let text = root.to_string_lossy().to_string();
                    add_root_to_form(&rt, &text);
                    if !added.iter().any(|item| item.eq_ignore_ascii_case(&text)) {
                        added.push(text);
                    }
                }
            }
            if added.is_empty() {
                show_info(
                    &rt,
                    "未识别到游戏目录",
                    "请把 .minecraft、包含 saves 的游戏目录、启动器实例目录或存档目录拖入窗口。",
                );
                return;
            }
            rt.ui.set_view(4);
            append_log(&rt, &format!("已通过拖放添加根目录：{}", added.join("；")));
            show_info(
                &rt,
                "已添加根目录",
                "已把拖放的目录加入设置页的根目录列表。\n\n请确认后点击「保存设置」使其生效。",
            );
        });
    }
    {
        let rt = rt.clone();
        ui.on_toggle_history_protect(move || {
            toggle_history_protect(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_edit_history_note(move || {
            edit_history_note(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_dialog_confirm(move || {
            handle_dialog_confirm(&rt);
        });
    }
    {
        let rt = rt.clone();
        ui.on_dialog_cancel(move || {
            hide_dialog(&rt);
        });
    }
}

fn enqueue_history_restore(rt: &Rc<Runtime>, replace: bool) {
    if world_by_index(rt, rt.ui.get_history_world_index()).is_none() {
        show_info(rt, "未选择", "请先选择一条快照");
        return;
    }
    let idx = rt.ui.get_selected_history();
    let row = if idx >= 0 {
        rt.history_data.borrow().get(idx as usize).cloned()
    } else {
        None
    };
    let Some(row) = row else {
        show_info(rt, "未选择", "请先选择一条快照");
        return;
    };
    let message = if replace {
        "将用该快照替换现有存档，原存档会自动备份到同级目录。确定吗？"
    } else {
        "将恢复到同级的新目录，不会覆盖当前存档。确定吗？"
    };
    show_confirm(
        rt,
        "确认恢复",
        message,
        "恢复",
        if replace { "hist_replace" } else { "hist_copy" },
        &row.sha,
    );
}

fn parse_policy_field(raw: &str, label: &str, min: usize, max: usize) -> Result<usize, String> {
    match raw.trim().parse::<usize>() {
        Ok(value) if value >= min && value <= max => Ok(value),
        _ => Err(format!("{label}需为 {min}–{max} 之间的整数。")),
    }
}

/// Read the retention controls currently shown on the settings page.
fn retention_policy_from_ui(rt: &Runtime) -> Result<RetentionPolicy, String> {
    let mode = match rt.ui.get_set_retention_mode() {
        0 => RetentionMode::Fixed,
        1 => RetentionMode::Daily,
        2 => RetentionMode::Gfs,
        _ => RetentionMode::All,
    };
    let keep = if matches!(mode, RetentionMode::Fixed | RetentionMode::Daily) {
        parse_policy_field(&rt.ui.get_set_history_keep(), "保留数量", 1, 10_000)?
    } else {
        20
    };
    let (daily, weekly, monthly) = if mode == RetentionMode::Gfs {
        (
            parse_policy_field(&rt.ui.get_set_retention_daily(), "GFS 日", 1, 3650)?,
            parse_policy_field(&rt.ui.get_set_retention_weekly(), "GFS 周", 0, 520)?,
            parse_policy_field(&rt.ui.get_set_retention_monthly(), "GFS 月", 0, 1200)?,
        )
    } else {
        (7, 4, 12)
    };
    Ok(RetentionPolicy {
        mode,
        keep,
        daily,
        weekly,
        monthly,
    })
}

fn save_settings(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再保存设置。");
        return;
    }
    let raw_interval = rt.ui.get_set_auto_interval().trim().to_string();
    let minutes = match raw_interval.parse::<i64>() {
        Ok(v) if (1..=1440).contains(&v) => v,
        _ => {
            show_info(rt, "间隔无效", "自动备份间隔请输入 1–1440 之间的整数分钟。");
            return;
        }
    };
    let policy = match retention_policy_from_ui(rt) {
        Ok(policy) => policy,
        Err(err) => {
            show_info(rt, "保留策略无效", &err);
            return;
        }
    };
    let model = rt.ui.get_set_roots();
    let roots: Vec<String> = (0..model.row_count())
        .filter_map(|i| model.row_data(i))
        .map(|s| s.to_string())
        .collect();
    let token = rt.ui.get_set_token().trim().to_string();
    let token_opt = if token.is_empty() {
        None
    } else {
        Some(token.as_str())
    };
    let repo = rt.ui.get_set_repo().trim().to_string();
    let branch = rt.ui.get_set_branch().trim().to_string();
    let result = rt
        .svc
        .save_settings(&repo, &branch, &roots, token_opt)
        .and_then(|_| {
            rt.svc.set_auto_backup_options(
                rt.ui.get_set_auto_enabled(),
                minutes,
                rt.ui.get_set_auto_exit(),
            )
        })
        .and_then(|_| rt.svc.set_retention(&policy))
        .and_then(|_| rt.svc.set_close_to_tray(rt.ui.get_set_close_to_tray()));
    if let Err(err) = result {
        show_info(rt, "保存失败", &err);
        return;
    }
    clear_cloud_cache(rt);
    refresh_worlds(rt);
    load_settings_form(rt);
    schedule_auto_from_config(rt);
    init_watcher(rt);
    append_log(rt, "设置已保存");
    show_info(
        rt,
        "已保存",
        "设置已保存，存档列表已刷新；自动备份定时器已按新设置更新。",
    );
}

fn test_connection(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再测试连接。");
        return;
    }
    rt.ui.set_connection_status("正在测试连接...".into());
    append_log(rt, "测试连接：正在检查仓库...");
    let mut cfg = rt.svc.get_config();
    cfg.repo = rt.ui.get_set_repo().trim().to_string();
    let branch = rt.ui.get_set_branch().trim().to_string();
    cfg.branch = if branch.is_empty() {
        "main".to_string()
    } else {
        branch
    };
    let token = rt.ui.get_set_token().trim().to_string();
    if !token.is_empty() {
        match crate::dpapi::encrypt_token(&token) {
            Ok(enc) => cfg.token_enc = enc,
            Err(err) => {
                show_info(rt, "Token 加密失败", &err);
                return;
            }
        }
    }
    enqueue_task(
        rt,
        "测试连接",
        false,
        After::TestConnection,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let head = svc.test_connection(&cfg, Some(log))?;
            Ok(Outcome::TestConnection(head))
        },
    );
}

fn request_prune_history(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再清理历史。");
        return;
    }
    let policy = match retention_policy_from_ui(rt) {
        Ok(policy) => policy,
        Err(err) => {
            show_info(rt, "保留策略无效", &err);
            return;
        }
    };
    let cfg = rt.svc.get_config();
    if cfg.repo.trim().is_empty() {
        show_info(rt, "未配置仓库", "请先填写并保存 Git 仓库。");
        return;
    }
    *rt.pending_prune.borrow_mut() = None;
    enqueue_task(
        rt,
        "预览清理历史",
        true,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let result = svc.preview_prune(&cfg, &policy, Some(log))?;
            Ok(Outcome::PrunePreview { policy, result })
        },
    );
}

fn edit_history_note(rt: &Rc<Runtime>) {
    let idx = rt.ui.get_selected_history();
    let row = if idx >= 0 {
        rt.history_data.borrow().get(idx as usize).cloned()
    } else {
        None
    };
    let Some(row) = row else {
        show_info(rt, "未选择", "请先选择一条快照");
        return;
    };
    rt.ui.set_dialog_title("编辑快照备注".into());
    rt.ui.set_dialog_message(
        format!(
            "快照：{}\n日期：{}\n\n备注只保存在本机（不会写入 Git 仓库），用来标记这次备份的内容。",
            short_sha(&row.sha),
            row.date
        )
        .into(),
    );
    rt.ui.set_dialog_confirm_text("保存备注".into());
    rt.ui.set_dialog_cancel_text("取消".into());
    rt.ui.set_dialog_show_cancel(true);
    rt.ui.set_dialog_show_input(true);
    rt.ui.set_dialog_input(row.note.into());
    rt.ui.set_dialog_error("".into());
    rt.ui.set_dialog_action("snapshot_note".into());
    rt.ui.set_dialog_payload(row.sha.into());
    rt.ui.set_dialog_visible(true);
}

fn toggle_history_protect(rt: &Rc<Runtime>) {
    let idx = rt.ui.get_selected_history();
    let row = if idx >= 0 {
        rt.history_data.borrow().get(idx as usize).cloned()
    } else {
        None
    };
    let Some(row) = row else {
        show_info(rt, "未选择", "请先选择一条快照");
        return;
    };
    let protected = !row.protected;
    if let Err(err) = rt.svc.set_snapshot_meta(&row.sha, &row.note, protected) {
        show_info(rt, "保存失败", &err);
        return;
    }
    let mut rows = rt.history_data.borrow().clone();
    if let Some(item) = rows.iter_mut().find(|item| item.sha == row.sha) {
        item.protected = protected;
    }
    publish_history(rt, rows, false);
    let message = if protected {
        format!("已保护快照 {}：清理时将永不删除", short_sha(&row.sha))
    } else {
        format!("已取消保护快照 {}", short_sha(&row.sha))
    };
    append_log(rt, &message);
}

fn request_verify_backup(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再验证备份。");
        return;
    }
    let cfg = rt.svc.get_config();
    if cfg.repo.trim().is_empty() {
        show_info(rt, "未配置仓库", "请先填写并保存 Git 仓库。");
        return;
    }
    enqueue_task(
        rt,
        "验证最新备份",
        false,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            let report = svc.verify_backup(&cfg, None, None, Some(log))?;
            Ok(Outcome::Verified(report))
        },
    );
}

fn request_gc_local(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再回收空间。");
        return;
    }
    let cfg = rt.svc.get_config();
    if cfg.repo.trim().is_empty() {
        show_info(rt, "未配置仓库", "请先填写并保存 Git 仓库。");
        return;
    }
    enqueue_task(
        rt,
        "回收本地空间",
        true,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            svc.run_gc(&cfg, Some(log))?;
            Ok(Outcome::Gc)
        },
    );
}

fn request_check_update(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再检查更新。");
        return;
    }
    enqueue_task(
        rt,
        "检查更新",
        false,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            log("正在查询 GitHub 最新发布...");
            let info = svc.check_update()?;
            Ok(Outcome::UpdateCheck(info))
        },
    );
}

fn request_export_diagnostics(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再导出诊断信息。");
        return;
    }
    enqueue_task(
        rt,
        "导出诊断信息",
        false,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            log("正在收集脱敏后的配置与日志...");
            let path = svc.export_diagnostics()?;
            Ok(Outcome::Diagnostics(path))
        },
    );
}

fn request_create_repo(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再创建仓库。");
        return;
    }
    let cfg = rt.svc.get_config();
    let spec = rt.ui.get_set_repo().trim().to_string();
    if spec.is_empty() {
        show_info(
            rt,
            "请填写仓库名",
            "请先在「仓库」输入框中填写要创建的仓库名（例如 my-world-vault 或 owner/repo），并确保已保存 GitHub Token。\n\n仅支持 GitHub；其他 Git 平台请手动创建仓库后填写地址。",
        );
        return;
    }
    if cfg.token_enc.trim().is_empty() {
        show_info(
            rt,
            "需要 GitHub Token",
            "创建私有仓库需要使用已保存的 GitHub Token。请先填写 Token 并点击「保存设置」，然后再试。",
        );
        return;
    }
    let message = format!(
        "将使用已保存的 GitHub Token 创建私有仓库：\n\n{spec}\n\n• 仅支持 GitHub\n• 只填仓库名时创建在当前 Token 用户下；owner/repo 可在对应账号/组织下创建\n• 创建后会把完整名称填回输入框，请再点击「保存设置」\n\n确定创建吗？"
    );
    show_confirm(rt, "创建私有仓库", &message, "创建", "create_repo", &spec);
}

fn request_diff_history(rt: &Rc<Runtime>) {
    if rt.ui.get_busy() {
        show_info(rt, "正在执行", "请等待当前任务完成后再对比快照。");
        return;
    }
    let idx = rt.ui.get_selected_history();
    let rows = rt.history_data.borrow().clone();
    let Some(current) = (if idx >= 0 {
        rows.get(idx as usize).cloned()
    } else {
        None
    }) else {
        show_info(rt, "未选择快照", "请先在历史快照列表中选择一条快照。");
        return;
    };
    let Some(older) = rows.get(idx as usize + 1).cloned() else {
        show_info(
            rt,
            "无法对比",
            "需要选中除最早一条以外的快照，才能与更早的一条对比。",
        );
        return;
    };
    let world_index = rt.ui.get_history_world_index();
    let worlds = rt.worlds_data.borrow().clone();
    let Some(world) = (if world_index >= 0 {
        worlds.get(world_index as usize).cloned()
    } else {
        None
    }) else {
        show_info(rt, "未选择存档", "请先在历史页左侧选择本地存档。");
        return;
    };
    let cfg = rt.svc.get_config();
    enqueue_task(
        rt,
        "对比快照",
        false,
        After::Silent,
        None,
        vec![],
        move |log| {
            let svc = AppService;
            log("正在比较两个快照的存档文件...");
            let entries = svc.snapshot_diff(&cfg, &world, &older.sha, &current.sha)?;
            Ok(Outcome::Diff {
                world: world.name.clone(),
                from: older.sha.clone(),
                to: current.sha.clone(),
                entries,
            })
        },
    );
}

fn handle_dialog_confirm(rt: &Rc<Runtime>) {
    let action = rt.ui.get_dialog_action().to_string();
    let payload = rt.ui.get_dialog_payload().to_string();
    if action.is_empty() {
        hide_dialog(rt);
        return;
    }
    match action.as_str() {
        "prune_history" => {
            hide_dialog(rt);
            let Some(policy) = rt.pending_prune.borrow_mut().take() else {
                show_info(rt, "没有待执行的清理", "请重新点击「清理旧历史」获取预览。");
                return;
            };
            let cfg = rt.svc.get_config();
            let label = format!("清理历史（{}）", policy.mode.label());
            enqueue_task(
                rt,
                &label,
                false,
                After::ReloadWorlds,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    let before = svc.repo_size();
                    let res = svc.prune_history_policy(&cfg, &policy, Some(log))?;
                    let after = svc.repo_size();
                    Ok(Outcome::Prune {
                        removed: res.removed,
                        kept: res.kept,
                        before_bytes: before,
                        after_bytes: after,
                    })
                },
            );
        }
        "snapshot_note" => {
            hide_dialog(rt);
            let note = rt.ui.get_dialog_input().trim().to_string();
            let row = rt
                .history_data
                .borrow()
                .iter()
                .find(|row| row.sha == payload)
                .cloned();
            let Some(row) = row else {
                show_info(rt, "快照不存在", "请刷新历史列表后重试。");
                return;
            };
            if let Err(err) = rt.svc.set_snapshot_meta(&payload, &note, row.protected) {
                show_info(rt, "保存失败", &err);
                return;
            }
            let mut rows = rt.history_data.borrow().clone();
            if let Some(item) = rows.iter_mut().find(|item| item.sha == payload) {
                item.note = note;
            }
            publish_history(rt, rows, false);
            append_log(rt, &format!("快照备注已更新：{}", short_sha(&payload)));
        }
        "create_repo" => {
            hide_dialog(rt);
            if payload.trim().is_empty() {
                return;
            }
            let cfg = rt.svc.get_config();
            let spec = payload;
            enqueue_task(
                rt,
                "创建私有仓库",
                false,
                After::Silent,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    log("正在请求 GitHub 创建私有仓库...");
                    let full = svc.create_private_repo(&cfg, &spec)?;
                    Ok(Outcome::RepoCreated(full))
                },
            );
        }
        "download_update" => {
            hide_dialog(rt);
            let Some(info) = rt.pending_update.borrow_mut().take() else {
                show_info(rt, "更新信息已失效", "请重新点击「检查更新」。");
                return;
            };
            enqueue_task(
                rt,
                "下载更新",
                false,
                After::Silent,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    let path = svc.download_update(&info, Some(log))?;
                    Ok(Outcome::UpdateDownloaded { info, path })
                },
            );
        }
        "install_update" => {
            hide_dialog(rt);
            let path = PathBuf::from(payload);
            if path.as_os_str().is_empty() {
                show_info(rt, "安装包路径缺失", "请重新检查更新并下载。");
                return;
            }
            enqueue_task(
                rt,
                "启动更新安装程序",
                true,
                After::Silent,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    log("正在启动安装程序...");
                    svc.install_update(&path)?;
                    Ok(Outcome::UpdateLaunching)
                },
            );
        }
        "restore_cloud" => {
            hide_dialog(rt);
            let cloud = rt
                .cloud_data
                .borrow()
                .iter()
                .find(|c| c.key == payload)
                .cloned();
            if let Some(c) = cloud {
                enqueue_cloud_restore(rt, c);
            }
        }
        "hist_copy" | "hist_replace" => {
            hide_dialog(rt);
            let replace = action == "hist_replace";
            let Some(world) = world_by_index(rt, rt.ui.get_history_world_index()) else {
                return;
            };
            let cfg = rt.svc.get_config();
            let sha = payload;
            enqueue_task(
                rt,
                "恢复存档",
                false,
                After::Restore,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    let res = svc.restore(&cfg, &world, Some(&sha), replace, Some(log))?;
                    log(&format!("恢复完成：{}", res.path));
                    if let Some(backup) = &res.backup {
                        log(&format!("原存档备份：{backup}"));
                    }
                    Ok(Outcome::Restore(res))
                },
            );
        }
        "backup_force" => {
            hide_dialog(rt);
            let worlds = worlds_from_keys(rt, &payload);
            enqueue_backup_worlds(rt, worlds, true, false);
        }
        "backup_conflict" => {
            hide_dialog(rt);
            let worlds = worlds_from_keys(rt, &payload);
            enqueue_backup_worlds(rt, worlds, true, true);
        }
        "delete_cloud_step1" => {
            let world = rt
                .worlds_data
                .borrow()
                .iter()
                .find(|w| w.key == payload)
                .cloned();
            if let Some(w) = world {
                let message = format!("请输入下方存档名称以确认删除云端存档：\n\n《{}》\n\n本地存档不会被删除；此操作仅移除 Git 仓库中的副本。历史快照仍可能保留。", w.name);
                rt.ui.set_dialog_title("删除云端存档 · 第 2 步确认".into());
                rt.ui.set_dialog_message(message.into());
                rt.ui.set_dialog_confirm_text("确认删除".into());
                rt.ui.set_dialog_show_cancel(true);
                rt.ui.set_dialog_show_input(true);
                rt.ui.set_dialog_input("".into());
                rt.ui.set_dialog_error("".into());
                rt.ui.set_dialog_action("delete_cloud_final".into());
                rt.ui.set_dialog_payload(w.key.clone().into());
            } else {
                hide_dialog(rt);
            }
        }
        "delete_cloud_final" => {
            let world = rt
                .worlds_data
                .borrow()
                .iter()
                .find(|w| w.key == payload)
                .cloned();
            let Some(w) = world else {
                hide_dialog(rt);
                return;
            };
            let typed = rt.ui.get_dialog_input().trim().to_string();
            if typed != w.name {
                rt.ui
                    .set_dialog_error(format!("名称不匹配，请准确输入「{}」", w.name).into());
                return;
            }
            hide_dialog(rt);
            let cfg = rt.svc.get_config();
            let label = format!("删除云端：{}", w.name);
            enqueue_task(
                rt,
                &label,
                false,
                After::ReloadWorlds,
                None,
                vec![],
                move |log| {
                    let svc = AppService;
                    let _ = svc.delete_cloud_world(&cfg, &w, Some(log))?;
                    Ok(Outcome::Reload)
                },
            );
        }
        _ => {
            hide_dialog(rt);
        }
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = Rc::new(AppWindow::new()?);
    let (task_tx, task_rx) = mpsc::channel::<Task>();
    std::thread::Builder::new()
        .name("ludus-worker".into())
        .spawn(move || {
            while let Ok(task) = task_rx.recv() {
                let progress = |m: &str| {
                    post_log(m.to_string());
                };
                let _cancel_scope = crate::cancel::enter(task.cancel.clone());
                let result = (task.run)(&progress);
                post_done(DoneMsg {
                    label: task.label,
                    quiet: task.quiet,
                    result,
                    after: task.after,
                    auto_next: task.auto_next,
                    conflict_keys: task.conflict_keys,
                });
            }
        })
        .map_err(|e| slint::PlatformError::Other(format!("启动后台线程失败：{e}")))?;

    let rt = Rc::new(Runtime {
        ui: ui.clone(),
        svc: AppService,
        task_tx,
        queue: RefCell::new(VecDeque::new()),
        logs: RefCell::new(VecDeque::new()),
        worlds_data: RefCell::new(Vec::new()),
        cloud_data: RefCell::new(Vec::new()),
        history_data: RefCell::new(Vec::new()),
        history_key: RefCell::new(String::new()),
        auto_generation: Cell::new(0),
        quitting: Cell::new(false),
        hidden_in_tray: Cell::new(false),
        scan_running: Cell::new(false),
        scan_pending: Cell::new(false),
        pending_prune: RefCell::new(None),
        pending_update: RefCell::new(None),
        current_cancel: RefCell::new(None),
        exit_watch: RefCell::new(HashMap::new()),
        warned_missing: RefCell::new(HashSet::new()),
        watcher: RefCell::new(None),
        last_auto_scan: Cell::new(Instant::now()),
        force_auto_check: Cell::new(false),
    });
    RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(rt.clone());
    });

    wire_callbacks(&rt);
    refresh_worlds(&rt);
    load_settings_form(&rt);
    init_watcher(&rt);
    update_game_status(&rt);
    schedule_auto_from_config(&rt);
    append_log(&rt, "Ludus Rust 原生版已启动");

    {
        let rt_close = rt.clone();
        ui.window().on_close_requested(move || {
            let cfg = rt_close.svc.get_config();
            if cfg.close_to_tray {
                rt_close.hidden_in_tray.set(true);
                append_log(
                    &rt_close,
                    "已隐藏到托盘后台；自动备份会继续运行，右键托盘图标可退出。",
                );
                CloseRequestResponse::HideWindow
            } else {
                quit_app(&rt_close);
                CloseRequestResponse::HideWindow
            }
        });
    }

    let game_timer = Timer::default();
    game_timer.start(TimerMode::Repeated, Duration::from_secs(8), || {
        with_rt(|rt| update_game_status(rt));
    });
    // Once per second: watch session.lock releases and apply the quiet-period rule.
    let exit_timer = Timer::default();
    exit_timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
        with_rt(supervise_exit_backups);
    });

    let tray = TrayIcon::new()?;
    {
        let rt_show = rt.clone();
        tray.on_show_requested(move || show_from_tray(&rt_show));
    }
    {
        let rt_backup = rt.clone();
        tray.on_backup_requested(move || run_auto_tick(&rt_backup, true));
    }
    {
        let rt_quit = rt.clone();
        tray.on_quit_requested(move || quit_app(&rt_quit));
    }
    tray.show()?;
    ui.show()?;
    let _ = slint::run_event_loop();
    RUNTIME.with(|cell| {
        *cell.borrow_mut() = None;
    });
    let _ = tray.hide();
    drop(game_timer);
    drop(exit_timer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::dropped_root_for;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn dropped_folders_map_to_game_roots() {
        let td = temp_dir("ludus_drop_roots_");
        let mc = td.join("official").join(".minecraft");
        touch(&mc.join("saves").join("Alpha").join("level.dat"), b"level");
        assert_eq!(dropped_root_for(&mc), mc);
        assert_eq!(dropped_root_for(&mc.join("saves").join("Alpha")), mc);
        assert_eq!(dropped_root_for(&mc.join("saves")), mc);
        assert_eq!(
            dropped_root_for(&mc.join("saves").join("Alpha").join("level.dat")),
            mc
        );
        let inst = td.join("PrismLauncher").join("instances").join("Main");
        touch(
            &inst
                .join(".minecraft")
                .join("saves")
                .join("Beta")
                .join("level.dat"),
            b"level",
        );
        assert_eq!(dropped_root_for(&inst), inst.join(".minecraft"));
        assert_eq!(
            dropped_root_for(&td.join("PrismLauncher")),
            td.join("PrismLauncher")
        );
        let modrinth = td.join("ModrinthApp");
        touch(
            &modrinth
                .join("profiles")
                .join("P1")
                .join("saves")
                .join("Gamma")
                .join("level.dat"),
            b"level",
        );
        assert_eq!(
            dropped_root_for(
                &modrinth
                    .join("profiles")
                    .join("P1")
                    .join("saves")
                    .join("Gamma")
            ),
            modrinth
        );
        assert_eq!(dropped_root_for(&modrinth.join("profiles")), modrinth);
        let plain = td.join("Game");
        touch(
            &plain.join("saves").join("Delta").join("level.dat"),
            b"level",
        );
        assert_eq!(dropped_root_for(&plain), plain);
        assert_eq!(dropped_root_for(&plain.join("saves").join("Delta")), plain);
        let _ = fs::remove_dir_all(&td);
    }
}
