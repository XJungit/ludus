# Ludus 架构说明（v0.7.5，Rust + Slint）

> 本文第 1–7 节描述 0.5.x 基线与运行机制；**0.6.0（P0）见第 9 节，0.7.0（P1）见第 10 节，0.7.1 补强见第 11 节，0.7.2 任务取消见第 12 节，0.7.3 连接测试反馈见第 13 节，0.7.4 开源发布见第 14 节，0.7.5 保留策略界面见第 15 节，以这七节为准**（如指纹已升级为 v3、自动备份按逐世界锁判断、清理改为保留策略 + 预览；0.7.0 增加通用 Git 远端、CLI、诊断导出、更新与快照对比等）。0.3.1 Python + Tkinter 实现保留在 `ludus/`、`tests/` 与 `build.ps1` 中作为参考基线与回归测试。三者共用同一数据目录、配置/状态格式与 Git 仓库布局。

## 1. 分层

```text
ui/app.slint    声明式深色界面：5 个页面、对话框、表格/列表、托盘组件、加载提示与维护区域
      │ 回调 / 属性绑定
      ▼
src/ui.rs       Slint 绑定、Runtime 状态、单 worker 串行任务队列、后台扫描任务、自动备份/托盘/关闭逻辑
      │ 只调用 AppService
      ▼
src/service.rs  AppService：设置、存档扫描/指纹迁移、备份、历史、恢复、删除、历史清理、仓库大小、测试连接
      │
      ▼
src/sync.rs     同步用例：备份（跳过未变化/冲突保护/冲突副本）、历史、云端列表、恢复、删除云端副本、历史重写
src/git.rs      系统 git.exe：init/fetch/add/commit/push/commit-tree/log/rev-list/force-with-lease/gc 等（隐藏控制台）
src/scanner.rs  存档发现、统计、v2 内容指纹、增量复制/移动、旧指纹兼容计算、root_slug
src/config.rs   %LOCALAPPDATA%\Ludus 配置/状态、原子写入、旧目录迁移、Token 读取
src/dpapi.rs    Windows DPAPI CryptProtectData / CryptUnprotectData
src/process.rs  Win32 Toolhelp32 枚举 javaw.exe，并检查已加载模块中的 LWJGL 以识别真实 Minecraft 进程
src/model.rs    Config / AppState / WorldInfo / CloudWorldInfo / Snapshot 等数据模型
src/main.rs     入口：windows_subsystem、应用互斥量 Local\Ludus.App 单实例检查与已有窗口唤醒
```

## 2. 模块职责

| 模块 | 职责 |
|---|---|
| `src/model.rs` | `WorldInfo`（key/name/instance/source/root）、`CloudWorldInfo`、`Snapshot`、`Config`（保留未知字段）、`AppState`、`RestoreResult`/`BackupResult` |
| `src/config.rs` | `%LOCALAPPDATA%\Ludus`（`LUDUS_HOME` / 旧 `MC_CLOUD_SAVE_HOME` 可覆盖）下的 JSON 读写、自动备份配置规范化、旧 `MCCloudSave` 迁移、DPAPI Token 存取 |
| `src/dpapi.rs` | 原生 DPAPI，Base64 存 `token_enc`，与 Python 0.3.1 完全兼容 |
| `src/git.rs` | 调用系统 git；认证头通过 `GIT_CONFIG_COUNT/GIT_CONFIG_KEY_0/GIT_CONFIG_VALUE_0` 注入，不出现在命令行；`GIT_TERMINAL_PROMPT=0`、`GIT_CONFIG_NOSYSTEM=1`；支持 `rev_list`、`commit_info`、`commit_tree`、`tree_of`、`push_commit_with_lease`、`reset_soft`、`update_remote_tracking`、`gc_now`；tar 导出带路径安全校验 |
| `src/scanner.rs` | 发现各启动器布局存档；`world_scan` 一趟扫描统计文件数/大小/最新修改时间/指纹；`world_fingerprint` 为 v2 内容哈希（排序相对路径 + 长度 + 文件内容 SHA-1）；`legacy_metadata_fingerprint` 供旧状态迁移；`copy_world` 增量复制并清理多余文件；`root_slug` 与 Python 兼容；复制时排除 `session.lock` 等 |
| `src/process.rs` | Toolhelp32 进程快照检测 `javaw.exe`；对每个候选进程枚举模块，仅当加载包含 `lwjgl` 的模块时才视为 Minecraft 运行，避免 HMCL 等启动器误报；模块无法枚举时保守视为运行中 |
| `src/sync.rs` | 备份（跳过未变化存档、增量复制、manifest 合并、冲突保护）、历史、云端存档枚举、恢复（新目录/替换前备份）、删除云端副本、`prune_history` 历史重写 |
| `src/service.rs` | 与 Python `AppService` 对齐的门面：设置、列表、`scan_worlds`、`migrate_fingerprints`、`auto_backup_candidates_from_scans`、`repo_size`、`prune_history`、云端列表、备份/历史/恢复/删除/连接测试 |
| `src/ui.rs` | Slint 绑定、Runtime、单 worker 串行队列、日志、对话框状态、后台扫描任务合并、自动备份定时器（UI 线程轻量检查 + worker 扫描/迁移/备份）、游戏状态定时器、托盘与关闭到托盘 |
| `ui/app.slint` | 0.5.1 中性暗色主题（近黑表面 + 发丝描边 + 单一青绿强调、近白主按钮）、左侧边栏导航（品牌、5 个页面、仓库盒、隐藏到托盘）、存档库/本地存档/云端存档/历史快照/设置五页、两栏设置、模态对话框、`SystemTrayIcon`、加载提示与仓库大小/保留数量/清理旧历史维护区 |
| `build.rs` | 编译 Slint UI；用 winresource 写入 `assets/app.ico` 与 0.5.2 版本信息；声明 `cargo:rerun-if-changed` 监听 `ui/app.slint`、`assets/app.ico`、`assets/app.png` |

## 3. 数据与状态

- 配置目录：`%LOCALAPPDATA%\Ludus`；`LUDUS_HOME` 可覆盖（测试隔离）。
- `config.json`：`repo`、`branch`、`roots`、`device_id`、`token_enc`、`auto_backup:{enabled, interval_minutes}`、`close_to_tray`；未知字段原样保留。
- `state.json`：`last_remote_commit`、`last_backup_at`、`worlds{key: {last_commit, last_backup_at, file_count, total_bytes, fingerprint}}`。
- `repo/`：本地 Git 工作库，对应远端 `worlds/<key>/...` 与 `manifest.json`。
- 旧目录 `%LOCALAPPDATA%\MCCloudSave` 首次运行时自动迁移为 `Ludus`；失败则回退使用旧目录，不丢配置。
- 0.5.0 的指纹以 `v2:` 开头；旧版元数据指纹在后台扫描后自动迁移，不产生备份候选或多余提交。

## 4. 关键流程

### 内容指纹与增量复制
1. `scanner::world_fingerprint` 遍历非排除文件，按相对路径排序，对「路径 + 文件长度 + 文件内容」计算 SHA-1 并加 `v2:` 前缀；仅改 mtime 或 touch 不会改变指纹，同大小同 mtime 但内容改变仍能检测。
2. `scanner::copy_world` 不删除整个目标目录：先按大小与 mtime 判断，一致时再逐字节比较确认；仅复制变化的文件，复制时通过临时文件 + rename 保留源 mtime；最后清理目标中已不存在的文件。
3. `scanner::legacy_metadata_fingerprint` 保留旧算法，仅用于把旧 state 指纹迁移为 v2；迁移不作为备份候选。

### 备份
1. UI 先检测 Minecraft 进程（真实加载 LWJGL 的 `javaw.exe`）；手动备份询问是否强制，自动备份直接跳过。
2. `git fetch`；检测远端是否被其他设备推进（基于 state 的 `last_remote_commit` 与本地 HEAD 的祖先关系）。
3. 对每个世界计算当前 v2 内容指纹；若仓库副本已存在且 state 中已是 `v2:` 指纹且与当前指纹相同，直接跳过复制；否则调用 `copy_world` 增量复制。
4. 只对实际被复制/变化的路径执行 `git add`；若 `git diff --cached --quiet` 显示无变化，不重写 manifest、不产生空提交，并在需要时更新 state 指纹。
5. 有变化时合并更新 manifest，提交 `[backup] ...` 并推送，更新 state（含 v2 指纹）。

### 历史快照清理（仓库瘦身）
1. 设置页调用 `repo_size` 显示本地仓库大小；用户输入保留最近 N 个快照（1–10000），经二次确认后执行。
2. `prune_history` 先 `git fetch`，要求本地 HEAD 与远端 HEAD 一致且没有未推送提交；提交总数不超过 N 时直接返回无需清理。
3. 取最新 N 个提交，用 `git commit-tree` 按原提交信息/作者/时间重建线性历史；校验新旧 HEAD 的 tree 完全一致，否则中止。
4. 先用 `push --force-with-lease` 推送新 HEAD；推送成功后才 `reset --soft` 本地、更新 remote tracking、执行 `git gc --prune=now`（gc 失败只写日志），并更新 state 的 `last_remote_commit` 与各 world 的 `last_commit`。
5. 该操作会重写远端历史，其他设备下次同步可能提示远端冲突，需要重新同步本地仓库；设置页有二次确认与提示。

### 云端存档独立列表与恢复
- `sync::list_cloud_entries` 先 `git fetch`，再读取远端 HEAD 的树与 `manifest.json`，按 `worlds/<root>/<instance>/<name>` 枚举全部云端存档，不依赖本地 `saves`。
- `AppService::list_cloud_worlds` 计算每个存档的本地存在状态与恢复目标目录（匹配 root_slug 与 versions/instances 布局，找不到则落到 root/saves）。
- 恢复规则：本地原目录不存在时直接恢复到原路径；本地原目录存在且非替换模式时另存为 `<name>_restored_<时间>`，绝不覆盖现有存档；替换模式先把旧存档移动为 `<name>_backup_<时间>`，失败时尝试还原。
- 恢复先导出到 `home/staging/restore_*`，校验 `level.dat` 后再移动；结束时清理暂存目录。

### 自动备份与后台扫描
- 设置页启用后使用 Slint `Timer` 按固定间隔触发；代次（generation）防止旧定时器回调生效。
- `run_auto_tick` 的 UI 线程只做轻量检查（配置、队列忙、游戏是否运行）；实际候选扫描、指纹迁移由 worker 任务 `AutoCheck` 完成，结果回到 UI 线程后更新扫描缓存并按需入队备份。
- 刷新本地列表（「刷新」、启动、备份/恢复完成）不再在 UI 线程扫描，而是将 `Scan` 任务加入单 worker 队列；已有扫描进行时新请求合并为一次 pending，旧列表保持显示；空列表首次加载显示「正在扫描存档...」。
- 候选范围：**仅 state 中已同步的存档**；本地 v2 指纹与 state 不一致才加入备份队列。
- 新存档不会自动上传，需先手动备份一次；删除云端存档后 state 移除该 key，自动备份不会重新上传，除非手动再次备份。
- 游戏运行中、无变化、当前队列忙时自动跳过或延后 30 秒；自动任务错误只写日志不弹窗。
- 一次自动备份完成后按间隔重新安排下一次定时器。

### 删除云端存档
- 第 1 步应用内警告，第 2 步必须输入完整存档名称；成功删除后从 manifest 移除对应项，提交 `[delete-cloud]` 并推送，更新 state；本地存档不变。

### 串行任务队列
- UI 通过 `mpsc` 通道向单个 worker 线程提交任务；忙时任务留在队列中按顺序执行，不丢弃。
- worker 只做 Git/网络/文件操作，进度与完成事件通过 `slint::invoke_from_event_loop` 回到 UI 线程；完成任务后仅在工作队列空闲且未 busy 时启动下一项，避免重复启动；空闲时没有轮询定时器。

### 单实例保护
- 启动时调用 `CreateMutexW` 创建 `Local\Ludus.App`，并检查 `GetLastError() == ERROR_ALREADY_EXISTS`；已有实例时查找标题为 `Ludus · 游戏存档库` 的窗口，`ShowWindow(SW_RESTORE)` + `SetForegroundWindow` 后退出新进程。
- 互斥量句柄保持到进程结束；安装器同样使用该 AppMutex 以便升级时关闭旧实例。

### 托盘与关闭
- `TrayIcon`（Slint `SystemTrayIcon`）菜单：打开 Ludus / 立即备份 / 退出；左键恢复窗口。
- 关闭窗口时若 `close_to_tray=true` 则隐藏窗口并保持进程/定时器运行；否则退出事件循环。

## 5. UI 设计与性能

- 0.5.1 视觉语言参考当前口碑较好的产品级暗色界面（Linear / Vercel / Raycast 一类）：近黑但非纯黑的中性色表面靠明度差分层、优先去边框而用发丝描边（白色约 5–8%）、排版层级（字号/字重/留白）多于盒子与线条、单一青绿强调色只作点睛、主按钮用近白；设置页拆为「GitHub 仓库与凭据」和「游戏根目录 / 自动备份 / 维护」两栏。
- 0.5.2：`InputBox` 的文本输入区按高度自适应居中（`y: max(4px, (parent.height - 20px) / 2)`），28px 小框中的「120」等值不再被裁切；侧栏底部改为固定尺寸块（标签、仓库盒、隐藏按钮绝对定位并贴底）；补齐图标变更监听，修掉只换图标时 exe 资源不重建的问题；系统任务栏旧图标来自 `%LOCALAPPDATA%\Microsoft\Windows\Explorer\iconcache_*.db` 缓存，删除并重启资源管理器即可刷新。
- 应用图标在 `make_icon.py` 中用 Pillow 生成（近黑圆角底 + 三层渐亮青绿快照条 + 柔光与发丝边），输出 `assets/app.ico`（16–256 多尺寸）与 `assets/app.png`，`build.rs` 在构建时嵌入 exe 资源，托盘与窗口图标共用。

## 6. UI 性能与资源

- 0.5.x 单 exe 约 8.5 MB（`opt-level="z"` + fat LTO + strip），无 Python/Tcl 运行时；Slint 软件渲染 + winit，空闲时无忙轮询。
- 存档扫描与统计在后台 worker 线程执行，UI 线程不做阻塞 IO；自动备份的候选计算也移到 worker。
- 列表使用 Slint `ListView`，存档行模型仅在数据变化时重建。
- 托盘常驻由系统托盘消息驱动；自动备份与游戏状态检测使用定时器（8 秒游戏状态探测，隐藏到托盘时保留自动备份定时器）。
- 本机同条件 4 次启动中位：0.4.2 为 109 ms / 34.22 MB 工作集，0.5.0 为 79 ms / 33.66 MB 工作集（私有约 14.15 MB）；0.5.1 只改 UI 与图标，运行时代码路径未变。

## 7. 测试与验证

- `tests/rust_core.rs`：隔离 `LUDUS_HOME` + 临时游戏目录 + 本地 bare remote；3 个测试串行运行，使用全局 `TEST_LOCK`。
  - `compatibility_and_core_flow`：root_slug/DPAPI 兼容、备份、无变化备份不触碰仓库副本（mtime 不变）、指纹、manifest 合并、历史恢复、云端缺失恢复、恢复替换前备份、冲突保护与冲突副本、删除云端不动本地、自动备份间隔校验、`close_to_tray`。
  - `content_fingerprint_and_incremental_copy`：v2 内容指纹、同大小同 mtime 内容变更检测、旧指纹不变、增量复制保留未变文件 mtime、删除文件清理、`session.lock` 排除。
  - `legacy_migration_and_history_prune`：旧指纹迁移不触发候选、5 个提交清理到 2 个、新旧 tree 一致、`removed == 3`、state 更新、清理后继续备份可达 3 个提交。
- Python 基线测试：`tests/e2e.py`、`tests/test_queue.py`、`tests/test_auto_backup.py`、`tests/test_cloud_restore.py`（0.3.1 回归）。
- CI：`.github/workflows/ci.yml` 在 Windows runner 上执行 `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --test rust_core`，安装 Inno Setup 后调用 `build-rust.ps1`，上传安装包 artifact；tag `v*` 自动发布 GitHub Release。
- 实测：真实私有 GitHub 仓库只读验证（DPAPI 解密真实 Token、云端列表、恢复 131 个文件逐字节一致）；0.5.0 在隔离环境 UI 验证了后台扫描、设置页仓库大小/维护区布局、25→20 个快照历史清理（本地/远端一致、state 更新）、单实例第二进程退出、1 分钟自动备份检测到变化并推送（20→21 个提交）、HMCL 启动器运行时不误判为 Minecraft。

## 8. Python 0.3.1 基线（保留）

- `ludus/ui/app.py`、`ludus/application/*`、`ludus/infrastructure/*` 为旧版实现，仍可运行与构建。
- `installer/Ludus-Python.iss` 为旧版安装器脚本；`installer/Ludus.iss` 与 `build-rust.ps1` 对应 Rust 0.7.5（同时包含 `Ludus.exe` 与 `ludus-cli.exe`）。
- 升级到 0.5.x 不需要手动迁移数据；旧指纹会在后台扫描时自动迁移；卸载 0.3.1 不会删除 `%LOCALAPPDATA%\Ludus`。
## 9. 0.6.0（P0）实现摘要

### 新增模块
- `src/cache.rs`：`scan_cache.json` 的逐文件缓存结构（相对路径、size、mtime_ns、sha256、每世界 last_deep_at）。
- `src/retention.rs`：纯函数保留策略规划器（fixed / daily / gfs / all；受保护快照恒保留）。
- `src/preflight.rs`：备份前只读检查——世界目录与 level.dat、不可读文件、仓库路径不得位于存档内、剩余空间 ≥ 存档大小 + 2 GB。
- `src/lockprobe.rs`：Win32 `LockFileEx` 非破坏性探测 `session.lock`；共享/锁冲突/拒绝访问视为占用。
- `src/fs_watch.rs`：`notify` 递归文件监听，只维护脏标记；监听失败或无事件超时自动退回全量 stat 扫描。
- `src/logging.rs`：JSONL 滚动日志（约 1.5 MB × 4）、稳定事件 id、operation id；`AppService` 长操作经 `run_logged` 同时写 UI 进度与日志。

### 与 0.5.x 的行为差异
1. **指纹与扫描**：`v3:` = SHA-256(相对路径 + 文件长度 + 逐文件 SHA-256)。`scanner::scan_world_cached` 首次/每 24 小时/强制深度时全量读；其余扫描仅 stat，size+mtime 一致复用 SHA-256。`AppService::scan_worlds` 与备份都使用同一缓存。从 v2 升级后首次备份做一次增量比对并补写清单，不改变世界内容。
2. **备份**：先做游戏进程检查与 `preflight`；载入缓存扫描，仓库副本存在 + state 为 v3 + 指纹一致 + 清单存在才跳过。复制后再次扫描，指纹变化则中止。复制采用流式 SHA-256 + 读回校验。为变化/缺少清单的世界写 `.ludus/manifests/<hash>.json`（逐文件大小与 SHA-256），与 `manifest.json` 一起提交。
3. **恢复与校验**：恢复在 `level.dat` 检查后用快照清单校验所有文件 SHA-256；`verify_backup` 执行 `git fsck --full`、比对树中文件集合/大小，并在临时目录逐文件重算哈希。旧快照无清单时仍可恢复，只报告 legacy。`staging/` 中超过 24 小时的 `restore_*`、`verify_*` 自动清理。
4. **保留与保护**：设置页策略为 fixed / daily / gfs / all；点击清理先异步 `preview_prune` 获取待删快照并弹窗确认，再 `prune_history_policy` 用 `commit-tree` 重建保留历史、`force-with-lease` 推送、`gc`。`state.snapshots` 保存本地备注与置顶保护（`SnapshotMeta`），清理时旧 SHA 到新 SHA 映射保留元数据。`run_gc` 提供独立本地空间回收。
5. **自动备份与退出**：`notify` 监听脏标记；无事件且距上次扫描不足 10 分钟时跳过定时扫描，否则最多 10 分钟兜底一次。候选按 `session.lock` 逐世界过滤：占用中的世界跳过，其余仍可备份（自动备份以 force 放行，手动备份仍要求确认）。界面每秒轮询 `lockprobe`：曾锁定→解锁后等待元数据静默 3 秒（最长 45 秒，仍变化则 1 分钟后重试），满足后触发一次自动检查。
6. **状态与配置新增**：`config.json` 的 `auto_backup.backup_on_exit`、`retention{mode, keep, daily, weekly, monthly}`；`state.json` 的 `snapshots{sha: {note, protected}}`；`scan_cache.json` 可删除；`logs/ludus.log` 不上传。
7. **界面**：设置页增加「退出世界后自动备份」、保留策略切换与清理/本地回收/验证最新备份按钮；历史页增加保护状态、★ 标记、保护/取消保护与备注编辑；根目录丢失时写日志告警一次且不清理任何记录。
8. **测试**：`tests/rust_core.rs` 7 项（原 3 项适配 v3 + 新增 4 项）：缓存/深度校验、保留策略与保护、远程 URL 与 PAT 范围/锁探测、清单校验与保护快照清理。
9. **版本与依赖**：`Cargo.toml` 0.6.0；新增 `sha2`、`notify`；`windows-sys` 增加存储文件系统与 IO 特性。

## 10. 0.7.0（P1）实现摘要

### 新增模块与接口
- `src/github.rs`：基于 `reqwest`（blocking + native-tls）的 GitHub REST 客户端。`POST /user/repos` 或 `POST /orgs/{org}/repos` 创建 private 仓库（先以 `GET /user` 校验 Token）；`GET /repos/XJungit/ludus/releases/latest` 读取最新 Release，忽略预发布后缀比较版本（`0.7.0-rc.1` 不高于 `0.7.0`）；只选择 `Ludus-Setup-*.exe`；下载到 `updates/` 并以流式 SHA-256 校验 Release API 的 `digest`（缺少 `sha256:` 摘要时拒绝安装）；通过 Inno Setup 静默参数启动安装器。
- `src/bin/ludus-cli.rs`：无头 CLI，复用 `AppService` 与同一数据目录。命令：`status`、`list [--cloud]`、`scan [--deep]`、`backup [--world] [--all] [--force] [--conflict-copy]`、`snapshots [--world] [--limit]`、`restore --world [--commit] [--replace]`、`verify [--world] [--commit]`、`prune [--apply] [--mode/--keep/--daily/--weekly/--monthly]`、`gc`、`test`、`diagnostics`、`repo-create <spec> [--save]`、`update-check`；全局 `--json`，进度写 stderr，退出码 0 成功 / 1 运行失败或校验未通过 / 2 参数错误。
- `src/service.rs`：新增 `create_private_repo`、`check_update`、`download_update`、`install_update`、`snapshot_diff`、`export_diagnostics`。诊断写入 `diagnostics/ludus-diagnostics-*.json`：配置的 `repo`、`roots`、`token_enc`、`device_id` 字段脱敏；日志与文本中替换 Token、仓库 URL、根目录、用户目录（USERPROFILE/LOCALAPPDATA/APPDATA/TEMP/LUDUS_HOME）以及 Windows 路径在 JSONL 中的双反斜杠转义形式；存档只保留匿名标签与计数；绝不上传。
- `src/git.rs`：新增 `DiffEntry { status, path }` 与 `diff_entries(from, to, path_prefix)`，调用 `git diff --name-status -z --find-renames`；`snapshot_diff` 仅保留目标世界前缀并去掉仓库路径前缀（清单与其他世界不出现）。

### 自动发现与远端
- `scanner::default_roots`：在原有 `%APPDATA%\.minecraft`、`%USERPROFILE%\.minecraft`、当前目录基础上，增加 `%APPDATA%` 下的 `PrismLauncher`、`MultiMC`、`ModrinthApp`、`ATLauncher\instances`、`CurseForge\minecraft`，以及 `%USERPROFILE%\curseforge\minecraft`（均只在目录存在时采用）。
- `scanner::candidate_world_dirs`：新增 Modrinth `profiles/<name>/saves` 与 `profiles/<name>/.minecraft/saves`；`instances/<name>/...` 仍支持 Prism/MultiMC/ATLauncher/CurseForge。`restore_parent` 同步支持 `profiles/<name>/saves`。
- `resolve_remote`（0.6.0）已支持 owner/repo、完整 HTTPS/HTTP/SSH/file URL 与本地路径；PAT 仅注入 github.com。0.7.0 仅将界面文案与自动建仓接入该通用模型。

### 界面
- `ui/app.slint` 与 `src/ui.rs`：新增回调 `create-repo`、`check-update`、`export-diagnostics`、`diff-history`；设置页左侧卡片增加「创建私有仓库」「检查更新」「导出诊断」按钮并更新仓库/Token 文案为通用 Git 描述；历史页恢复选项增加「对比上一快照」；侧栏与云端页的 GitHub 专属文案改为 Git 通用文案。
- 新 Outcome：`UpdateCheck(Option<UpdateInfo>)`、`UpdateDownloaded { info, path }`、`UpdateLaunching`、`Diagnostics(PathBuf)`、`RepoCreated(String)`、`Diff { world, from, to, entries }`；Runtime 增加 `pending_update`。更新流程：检查 → 确认 → 后台下载并按摘要校验 → 提示「退出并安装」→ 启动安装器后退出应用。
- 0.7.0 界面仍为中文，尚未实现中英切换。

### 安装、便携与卸载
- `installer/Ludus.iss` 的 `[Files]` 同时包含 `Ludus.exe` 与 `ludus-cli.exe`；`[Code] CurUninstallStepChanged` 在卸载结束时若 `%LOCALAPPDATA%\Ludus` 存在，询问是否删除（默认「否」），仅 `DelTree` 该目录，不处理游戏存档、远端仓库或便携 `LudusData`。
- `src/config.rs` 的 `get_home` 已支持 exe 同目录 `portable.flag` → 同目录 `LudusData`；`LUDUS_HOME` 环境变量优先；README 补充说明。

### 版本、测试与限制
- `Cargo.toml`、`build.rs`、`build-rust.ps1`、`installer/Ludus.iss` 版本 0.7.0；新增 `reqwest = { version = "0.12", default-features = false, features = ["blocking","json","native-tls"] }` 与 `[[bin]] ludus-cli`。
- `tests/rust_core.rs` 共 9 项：新增 `snapshot_diff_and_diagnostics_redaction`（文件级 diff、排除清单、诊断脱敏含转义路径与 JSON 字段）与 `cli_status_json_and_usage_errors`（`--json status`、退出码 2）；`src/github.rs` 内 2 个单元测试（版本比较含预发布、仓库名解析）。CI 的 `cargo test --test rust_core` 会自动构建并测试 `ludus-cli`。
- 已知限制：未实现完整中英双语界面、任务取消、拖放根目录；自动更新未做 Authenticode 代码签名和独立 Ed25519 签名，仅依赖 HTTPS + GitHub Release 资产 SHA-256 摘要；自动建仓仅支持 GitHub；Windows 安装包仍使用中文向导。发布仓库 `XJungit/ludus` 在 0.7.0/0.7.1 时为私有（0.7.4 起已公开），0.7.0 的更新检查为匿名请求，无法读取私有仓库 Release；需要将发布仓库设为公开，或后续加入专用更新凭据。

## 11. 0.7.1 补强摘要

- **私有发布仓库的更新**：`src/github.rs` 新增 `check_for_update_with_token(current, token)`，API 请求可带 `Authorization: Bearer`；`download_update(info, progress, token)` 在存在 `api_url` 时通过 GitHub API 资产地址（`Accept: application/octet-stream`）下载私有 Release 安装包，认证请求失败会回退匿名地址。`UpdateInfo.api_url` 不参与 CLI JSON 序列化。
- **Token 选择**：`src/service.rs` 的 `update_token` 优先读取环境变量 `LUDUS_UPDATE_TOKEN`，否则读取 `config.json` 中经 DPAPI 保存的 GitHub Token；仅用于更新检查与下载，不写入日志或诊断。匿名/无权限的 404 与 Token 无权限的错误信息分别说明。发布页回退（`releases/latest` 重定向）和 `<installer>.sha256` 校验文件获取摘要仍用于匿名或 API 限流场景。
- **脱敏**：诊断导出的敏感值集合加入 `LUDUS_UPDATE_TOKEN`，日志中出现时替换为 `<已隐藏>`。
- **拖放根目录**：`ui/app.slint` 在窗口根部增加 `DropArea`，`can-drop-files(data-transfer) -> bool` 与 `drop-files(data-transfer)` 由 Rust 实现；`src/ui.rs` 的 `dropped_root_for` 将拖入的 `.minecraft`、游戏根、启动器实例目录（含 `.minecraft`）、`saves` 目录、`profiles`/`instances`/`versions` 目录或单个存档目录映射为实际根目录，并复用 `add_root_to_form` 去重；界面切到设置页并提示点击「保存设置」。
- **测试**：新增 `ui::tests::dropped_folders_map_to_game_roots`（官方、Prism/.minecraft 实例、Modrinth profiles、普通 saves 布局）与 `github::tests::authenticated_private_asset_download`（`#[ignore]`，需设置 `LUDUS_UPDATE_TOKEN`；本地已用 gh 凭据对 v0.7.0 私有 Release 资产实测下载 6.4 MB 并通过 SHA-256 校验）。`check_for_update_with_token` 已用同一 Token 实测返回“无更新”。
- **版本与文档**：`Cargo.toml`、`build.rs`、`build-rust.ps1`、`installer/Ludus.iss` 升级到 0.7.1；README / README.en.md 更新自动更新、LUDUS_UPDATE_TOKEN 与拖放根目录说明。
- **仍未完成**：完整中英双语界面切换。

## 12. 0.7.2 任务取消摘要

- **取消令牌（`src/cancel.rs`）**：`enter(Arc<AtomicBool>)` 为后台 worker 线程安装当前任务的取消标记并返回 RAII guard；`check()` 在标记置位时返回 `CANCELLED = "已取消"`，无标记（CLI/测试/UI 线程）时恒为 Ok。任务结束后 guard 自动清除。
- **UI（`src/ui.rs`、`ui/app.slint`）**：`Task` 增加 `cancel: Arc<AtomicBool>`；Runtime 保存当前运行任务的 `current_cancel`。状态栏在 `busy` 时显示「取消任务」按钮（`cancel-task` 回调）：点击后清空排队任务，并置位当前任务的取消标记；`handle_done` 清空 `current_cancel`，把 `已取消` 与真正失败区分开（不弹「操作失败」，非静默任务弹「任务已取消」）。错误状态仍正确恢复云端/历史加载标志。
- **安全检查点**：`scanner::copy_file_preserving_mtime`（每个 64 KB 块，取消时删除临时文件）、`copy_world_recursive` / `prune_extra_files` / `copy_dir_all`（每个条目）；`sync::backup`（开始、fetch 后、逐世界扫描前、保存缓存后、写清单前、冲突副本逐世界）；`restore`（开始、fetch 后、导出前后、校验后移动前）；`verify_backup` 与 `verify_extracted_world`（清单/逐文件哈希前）；`delete_cloud_world`（删除本地仓库副本前）、`list_cloud_entries`、`history`、`prune_inner`（提交树重建前及每轮）、`run_gc` 开始；`github::download_update`（每个读取块，取消时删除 `.part`）。
- **取消时机约束**：所有检查点都放在会破坏一致性的阶段之前（Git commit/push、restore 移动文件夹、prune 推送等之后不再检查），因此取消不会留下半提交或半恢复。已在执行且无法协作中断的 Git 传输/fsck、目录移动会等当前步骤完成。
- **测试**：`tests/rust_core.rs` 新增 `cancellation_stops_before_mutation_and_can_be_cleared`：置位取消标记时备份在远端无任何提交、复制在首个条目返回 `已取消`、清除标记后同一作用域备份成功。安装版/调试版界面已实测：大存档备份中点击「取消任务」弹出「任务已取消」，日志记录「已取消：备份全部（2 个存档）」，远端仓库未被修改；随后再次备份成功。
- **版本与文档**：Cargo.toml、build.rs、build-rust.ps1、installer/Ludus.iss 升级到 0.7.2；README / README.en.md 增加任务取消说明与限制；仍未完成中英双语界面切换。

## 13. 0.7.3 连接测试反馈修复

- **问题**：`Outcome::TestConnection` 原先只调用 `append_log` 写入概览页的同步日志，设置页不显示日志；连接成功时界面没有任何可见反馈，用户无法判断是否连通。失败时虽然会弹「操作失败」弹窗，但设置页也没有保留结果。
- **修复**：`src/ui.rs` 的 `Outcome::TestConnection(Some(head))` 弹出「连接成功」对话框，内容包含仓库、分支、远端 HEAD，并提示保存后可备份；空仓库则提示首次备份会创建首个提交。`Outcome::TestConnection(None)` 同样弹窗。设置页新增 `connection-status` 属性（`ui/app.slint`），在 Token 状态下方显示「正在测试连接...」「✓ 连接成功：…」或「✗ 连接失败：…」并保留到下次保存设置/重新加载表单。
- **失败反馈**：`handle_done` 的错误分支对 `测试连接` 额外写入 `connection-status`；最终弹窗标题改为「连接失败」（其他任务仍为「操作失败」）。
- **测试**：隔离临时 `LUDUS_HOME` + 本地 bare remote 实测：空仓库连接成功弹窗显示仓库/分支/远端为空且卡片保留状态；将配置改为不存在的仓库后弹「连接失败」并显示 git fetch 错误、卡片显示「✗ 连接失败：…」。由于本机已有用户正在运行的 Ludus，测试时临时将 debug 构建的互斥量改为 `Local\Ludus.TestOnly`，验证后已恢复 `Local\Ludus.App`；未关闭用户实例。
- **版本**：Cargo.toml、build.rs、build-rust.ps1、installer/Ludus.iss 升级到 0.7.3；README / README.en.md 同步说明。

## 14. 0.7.4 开源发布准备

- **许可证**：项目代码以 GPL-3.0-only 发布；`LICENSE` 为 GNU GPLv3 全文；`Cargo.toml` 增加 `license = "GPL-3.0-only"` 与 `repository`。Slint 1.19.1 选择其 GPL-3.0-only 选项（其余直接/间接依赖为 MIT、Apache-2.0、BSD、ISC、Zlib 等宽松许可）；`THIRD_PARTY_NOTICES.md` 列出 Cargo.lock 中 589 个依赖的版本、许可证表达式与仓库链接，并注明 Inno Setup 简体中文翻译（MIT）与 Minecraft 商标声明。
- **GPLv3 交互界面法律声明**：侧栏新增「关于 Ludus · 许可证」按钮（Slint 回调 `show-about`、`show_about()`），对话框显示版本、版权（2026 XJungit 与 Ludus 贡献者）、无担保声明、GPLv3 说明及许可证/源码链接；安装包和绿色版附带 `LICENSE.txt` 与 `THIRD_PARTY_NOTICES.md`。Windows 版本资源增加 `LegalCopyright`。
- **安装器**：`DefaultDirName` 从个人路径改为 `{autopf}\Ludus`；增加 `LicenseFile` 许可页、发布/支持/更新网址与版权版本资源；Python 基线安装器同步移除个人路径并附带许可证文件。
- **开源文档**：新增 `CONTRIBUTING.md`、`SECURITY.md`、`CODE_OF_CONDUCT.md`（Contributor Covenant 2.1）、Issue 表单、PR 模板与 Dependabot 配置（Cargo、GitHub Actions 每周检查）。
- **CI 加固**：顶层权限改为 `contents: read`；新增 `cargo test --lib`，集成测试串行运行；`build` 与 `release` 拆分，只有 `v*` tag 触发的 release job 拥有 `contents: write`，并通过 `GH_REPO` 指定发布仓库；checkout 不保留凭据；Action 固定到完整提交 SHA；PR 运行支持并发取消。
- **公开仓库**：`XJungit/ludus` 可见性改为 public，填写描述与主题；启用 secret scanning/push protection、Dependabot 告警与安全更新、私密漏洞报告。更新检查对公开 Release 可匿名访问，`LUDUS_UPDATE_TOKEN` 仅作为私有 fork 或 API 限额的可选覆盖。
- **验证**：`cargo fmt`、Clippy、单元测试与 10 项集成测试通过；用隔离 `LUDUS_HOME` 的界面测试验证「关于 Ludus · 许可证」对话框；v0.7.4 tag CI 全绿并生成 Release；仓库公开后用匿名 GitHub API、`git ls-remote` 与匿名下载校验安装包和 `.sha256`。

## 15. 0.7.5 保留策略界面说明

- **GFS 控件**：`ui/app.slint` 设置页不再显示含糊的「日 / 周 / 月（GFS 日/周/月）」标签，改为「最近 [日] 天 · [周] 周 · [月] 月」；下方新增随输入值变化的说明：今天的全部快照保留，最近 N 天每天、N 周每周、N 月每月各保留最新 1 个快照（按日历日、ISO 周、自然月计算；周/月填 0 表示跳过该层）。
- **按天模式**：改为「保留最近 [N] 天」+ 独立说明行「最近 N 天内的全部快照保留；更早的每天保留最新 1 个」，避免原先行内长文案被误读。
- **裁切修复**：自动备份提示补上 `wrap: word-wrap`，不再被右侧卡片边缘裁掉。
- **逻辑未变**：`src/retention.rs` 的 GFS 规划器保持原语义（今天全部保留；日/周/月窗口各保留每组最新一个；置顶快照恒保留），现有 `retention_policies_and_protection` 集成测试继续覆盖。
- **版本与验证**：Cargo.toml、build.rs、build-rust.ps1、installer/Ludus.iss 升级到 0.7.5；README / README.en.md 同步 GFS 说明。用隔离 `LUDUS_HOME` 的界面测试验证 GFS 与按天模式显示；fmt、Clippy、单元与 10 项集成测试通过后打 tag 发布。
