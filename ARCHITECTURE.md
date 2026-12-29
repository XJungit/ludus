# Ludus 架构说明（v0.4.x，Rust + Slint）

> 0.4.x 为 Rust + Slint 原生实现；0.3.1 Python + Tkinter 实现保留在 `ludus/`、`tests/` 与 `build.ps1` 中作为参考基线与回归测试。两者共用同一数据目录、配置/状态格式与 GitHub 仓库布局。

## 1. 分层

```text
ui/app.slint    声明式深色界面：5 个页面、对话框、表格/列表、托盘组件
      │ 回调 / 属性绑定
      ▼
src/ui.rs       Slint 绑定、Runtime 状态、单 worker 串行任务队列、自动备份/托盘/关闭逻辑
      │ 只调用 AppService
      ▼
src/service.rs  AppService：设置、存档列表、自动备份候选、备份/历史/恢复/删除/测试连接
      │
      ▼
src/sync.rs     同步用例：备份（冲突保护/冲突副本）、历史、云端列表、恢复、删除云端副本
src/git.rs      系统 git.exe：init/fetch/add/commit/push/export_tree/log 等（隐藏控制台）
src/scanner.rs  存档发现、统计、指纹、复制/移动、root_slug
src/config.rs   %LOCALAPPDATA%\Ludus 配置/状态、原子写入、旧目录迁移、Token 读取
src/dpapi.rs    Windows DPAPI CryptProtectData / CryptUnprotectData
src/process.rs  Win32 Toolhelp32 检测 javaw.exe
src/model.rs    Config / AppState / WorldInfo / CloudWorldInfo / Snapshot 等数据模型
src/main.rs     入口：windows_subsystem、应用互斥量 Local\Ludus.App、启动 UI
```

## 2. 模块职责

| 模块 | 职责 |
|---|---|
| `src/model.rs` | `WorldInfo`（key/name/instance/source/root）、`CloudWorldInfo`、`Snapshot`、`Config`（保留未知字段）、`AppState`、`RestoreResult`/`BackupResult` |
| `src/config.rs` | `%LOCALAPPDATA%\Ludus`（`LUDUS_HOME` / 旧 `MC_CLOUD_SAVE_HOME` 可覆盖）下的 JSON 读写、自动备份配置规范化、旧 `MCCloudSave` 迁移、DPAPI Token 存取 |
| `src/dpapi.rs` | 原生 DPAPI，Base64 存 `token_enc`，与 Python 0.3.1 完全兼容 |
| `src/git.rs` | 调用系统 git；认证头通过 `GIT_CONFIG_COUNT/GIT_CONFIG_KEY_0/GIT_CONFIG_VALUE_0` 注入，不出现在命令行；`GIT_TERMINAL_PROMPT=0`、`GIT_CONFIG_NOSYSTEM=1`；tar 导出带路径安全校验 |
| `src/scanner.rs` | 发现各启动器布局存档；统计文件数/大小；`world_fingerprint`（文件数、总字节、最新 mtime、mtime 之和）；`root_slug` 与 Python 兼容；复制时排除 `session.lock` 等 |
| `src/process.rs` | Toolhelp32 快照检测 `javaw.exe` |
| `src/sync.rs` | 备份、历史、云端存档枚举、恢复（新目录/替换前备份）、删除云端副本；冲突检测与冲突副本 |
| `src/service.rs` | 与 Python `AppService` 对齐的门面：设置、列表、云端列表（本地存在/恢复目标）、自动备份候选、备份/历史/恢复/删除/连接测试 |
| `src/ui.rs` | Slint 绑定、Runtime、单 worker 串行队列、日志、对话框状态、自动备份定时器、游戏状态定时器、托盘与关闭到托盘 |
| `ui/app.slint` | 深色主题（与 Python 调色板一致）、存档库/本地存档/云端存档/历史快照/设置五页、模态对话框、`SystemTrayIcon` |
| `build.rs` | 编译 Slint UI；用 winresource 写入 `assets/app.ico` 与 0.4.x 版本信息 |

## 3. 数据与状态

- 配置目录：`%LOCALAPPDATA%\Ludus`；`LUDUS_HOME` 可覆盖（测试隔离）。
- `config.json`：`repo`、`branch`、`roots`、`device_id`、`token_enc`、`auto_backup:{enabled, interval_minutes}`、`close_to_tray`；未知字段原样保留。
- `state.json`：`last_remote_commit`、`last_backup_at`、`worlds{key: {last_commit, last_backup_at, file_count, total_bytes, fingerprint}}`。
- `repo/`：本地 Git 工作库，对应远端 `worlds/<key>/...` 与 `manifest.json`。
- 旧目录 `%LOCALAPPDATA%\MCCloudSave` 首次运行时自动迁移为 `Ludus`；失败则回退使用旧目录，不丢配置。

## 4. 关键流程

### 备份
1. UI 先检测 Minecraft 进程；手动备份询问是否强制，自动备份直接跳过。
2. `git fetch`；检测远端是否被其他设备推进（基于 state 的 `last_remote_commit` 与本地 HEAD 的祖先关系）。
3. 复制存档文件到本地工作库对应目录；若目标路径无实际变化（`git diff --cached --quiet`），直接返回未变化，不重写 manifest、不产生空提交。
4. 有变化时合并更新 manifest，提交 `[backup] ...` 并推送，更新 state（含本地文件指纹）。

### 云端存档独立列表与恢复
- `sync::list_cloud_entries` 先 `git fetch`，再读取远端 HEAD 的树与 `manifest.json`，按 `worlds/<root>/<instance>/<name>` 枚举全部云端存档，不依赖本地 `saves`。
- `AppService::list_cloud_worlds` 计算每个存档的本地存在状态与恢复目标目录（匹配 root_slug 与 versions/instances 布局，找不到则落到 root/saves）。
- 恢复规则：本地原目录不存在时直接恢复到原路径；本地原目录存在且非替换模式时另存为 `<name>_restored_<时间>`，绝不覆盖现有存档；替换模式先把旧存档移动为 `<name>_backup_<时间>`，失败时尝试还原。
- 恢复先导出到 `home/staging/restore_*`，校验 `level.dat` 后再移动；结束时清理暂存目录。

### 自动备份
- 设置页启用后使用 Slint `Timer` 按固定间隔触发；代次（generation）防止旧定时器回调生效。
- 候选范围：**仅 state 中已同步的存档**；本地文件指纹与 state 不一致才加入备份队列。
- 新存档不会自动上传，需先手动备份一次；删除云端存档后 state 移除该 key，自动备份不会重新上传，除非手动再次备份。
- 游戏运行中、无变化、当前队列忙时自动跳过或延后 30 秒；自动任务错误只写日志不弹窗。
- 一次自动备份完成后按间隔重新安排下一次定时器。

### 删除云端存档
- 第 1 步应用内警告，第 2 步必须输入完整存档名称；成功删除后从 manifest 移除对应项，提交 `[delete-cloud]` 并推送，更新 state；本地存档不变。

### 串行任务队列
- UI 通过 `mpsc` 通道向单个 worker 线程提交任务；忙时任务留在队列中按顺序执行，不丢弃。
- worker 只做 Git/网络/文件操作，进度与完成事件通过 `slint::invoke_from_event_loop` 回到 UI 线程；空闲时没有轮询定时器。

### 托盘与关闭
- `TrayIcon`（Slint `SystemTrayIcon`）菜单：打开 Ludus / 立即备份 / 退出；左键恢复窗口。
- 关闭窗口时若 `close_to_tray=true` 则隐藏窗口并保持进程/定时器运行；否则退出事件循环。

## 5. UI 性能与资源

- 单 exe（约 11.8 MB），无 Python/Tcl 运行时；Slint 软件渲染 + winit，空闲时无忙轮询。
- 后台线程执行所有 Git/网络/历史加载；UI 线程不做阻塞 IO。
- 列表使用 Slint `ListView`，存档行模型仅在数据变化时重建。
- 托盘常驻由系统托盘消息驱动；自动备份与游戏状态检测使用定时器（8 秒游戏状态探测，隐藏到托盘时保留自动备份定时器）。

## 6. 测试与验证

- `tests/rust_core.rs`：隔离 `LUDUS_HOME` + 临时游戏目录 + 本地 bare remote；覆盖 root_slug/DPAPI 兼容、备份、无变化不提交、指纹、manifest 合并、历史恢复、云端缺失恢复、冲突保护与冲突副本、删除云端不动本地、自动备份间隔校验、close_to_tray。
- Python 基线测试：`tests/e2e.py`、`tests/test_queue.py`、`tests/test_auto_backup.py`、`tests/test_cloud_restore.py`（0.3.1 回归）。
- 实测：真实私有 GitHub 仓库只读验证（DPAPI 解密真实 Token、云端列表、恢复 131 个文件逐字节一致）；隔离环境 UI 全流程（恢复、设置保存、1 分钟自动备份、关闭到托盘）；Python 0.3.1 vs Rust 0.4.0 体积/启动/内存/CPU 对比见 README（0.4.1 修复图标显示，0.4.2 补充修改时间与备份时间）。

## 7. Python 0.3.1 基线（保留）

- `ludus/ui/app.py`、`ludus/application/*`、`ludus/infrastructure/*` 为旧版实现，仍可运行与构建。
- `installer/Ludus-Python.iss` 为旧版安装器脚本；`installer/Ludus.iss` 与 `build-rust.ps1` 对应 Rust 0.4.2。
- 升级到 0.4.2 不需要迁移数据；卸载 0.3.1 不会删除 `%LOCALAPPDATA%\Ludus`。