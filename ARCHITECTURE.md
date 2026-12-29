# Ludus 架构说明（v0.3.1 基线）

> 当前实现为 Python 3.12+ / Tkinter 基线；下一步将按既定方向迁移到 **Rust + Slint** 原生实现，迁移期间保留本文件中的功能契约与数据兼容约束。

## 1. 分层

```text
ludus/ui/        app.py（Tkinter 窗口、卡片复用、串行任务队列、自动备份 UI、托盘控制）
                 theme.py / icons.py / tray.py（Win32 Shell_NotifyIcon，独立线程消息循环）
      │ 只调用 AppService，不直接访问 Git/配置
      ▼
ludus/application/  app_service.py（唯一门面） + sync_service.py（备份/历史/恢复/删除用例）
      │ 只调用 infrastructure/domain
      ▼
ludus/infrastructure/  config_store.py · dpapi.py · git_gateway.py · world_scanner.py · process_guard.py
      ▼
ludus/domain.py   纯数据模型（WorldInfo 等）与排除规则
```

CLI 是 `application` 的薄适配层；UI 与核心严格解耦。

## 2. 模块职责

| 模块 | 职责 |
|---|---|
| `domain.py` | `WorldInfo`（key/name/instance/source/root）与排除文件/目录规则 |
| `config_store.py` | `%LOCALAPPDATA%\Ludus`（兼容旧目录迁移）下的 config/state JSON 读写、自动备份配置规范化、Token 环境变量 |
| `dpapi.py` | Windows DPAPI `CryptProtectData/CryptUnprotectData`，Base64 存 Token |
| `git_gateway.py` | 调用系统 git.exe（隐藏控制台），`http.extraheader` 传 PAT，初始化/fetch/add/commit/push/导出 |
| `world_scanner.py` | 发现各启动器布局存档；快速统计文件数/大小；`world_fingerprint` 变化检测 |
| `process_guard.py` | Win32 Toolhelp32 快照检测 `javaw.exe`，异常回退 tasklist（无窗口） |
| `sync_service.py` | 备份（冲突中止/冲突副本）、历史、恢复（新目录/替换前备份）、删除云端副本、写入本地变化指纹 |
| `app_service.py` | UI/CLI 共用门面：设置、自动备份配置、候选筛选、备份/历史/恢复/删除、测试连接 |
| `ui/app.py` | 深色 UI、懒加载视图、卡片控件复用、图标缓存、事件驱动轮询、串行任务队列、自动备份定时器、托盘生命周期、**云端存档独立视图** |
| `ui/tray.py` | 纯 ctypes Win32 托盘：隐藏窗口在线程内建消息循环，左键/右键菜单通过队列通知 Tk 线程 |

## 3. 数据与状态

- 配置目录：`%LOCALAPPDATA%\Ludus`；`LUDUS_HOME` 可覆盖（测试隔离）。
- `config.json`：`repo`、`branch`、`roots`、`device_id`、`token_enc`、`auto_backup:{enabled, interval_minutes}`、`close_to_tray`。
- `state.json`：`last_remote_commit`、`last_backup_at`、`worlds{key: {last_commit, last_backup_at, file_count, total_bytes, fingerprint}}`。
- `repo/`：本地 Git 工作库，对应远端 `worlds/<key>/...` 与 `manifest.json`。
- 旧目录 `%LOCALAPPDATA%\MCCloudSave` 首次运行时自动迁移为 `Ludus`；失败则回退使用旧目录，不丢配置。

## 4. 关键流程

### 备份
1. `process_guard` 检测 Minecraft 进程；手动备份询问是否强制，自动备份直接跳过。
2. `git fetch`；检测远端是否被其他设备推进（基于 state 的 `last_remote_commit` 与本地 HEAD 的祖先关系）。
3. 复制存档文件到本地工作库对应目录，更新 manifest，提交 `[backup] ...` 并推送。
4. 更新 state（含本地文件指纹 `fingerprint`）。
5. 若 Git 无文件变化：不推送新提交，仅把最新指纹补写进 state，避免自动备份重复触发网络操作。

### 云端存档独立列表与恢复
- `sync_service.list_cloud_worlds` 先 `git fetch`，再读取远端 HEAD 的 `ls-tree` 与 `manifest.json`，按 `worlds/<root>/<instance>/<name>` 枚举全部云端存档；不依赖本地 `saves` 目录。
- `AppService.list_cloud_worlds` 计算每个存档的本地存在状态与恢复目标目录（匹配 root_slug 与 versions/instances 布局，找不到则落到 root/saves）。
- `restore` 规则：本地原目录不存在时，直接把快照恢复到原路径；本地原目录存在且非替换模式时，另存为 `<name>_restored_<时间>`，绝不覆盖现有存档。
- UI 顶部新增「云端存档」标签页：显示全部云端存档、最近备份、快照与「本地存在/本地缺失」；「从云端恢复到本地」为异步任务，完成后刷新本地列表与云端状态。

### 自动备份
- 设置页启用后，通过 Tk `after` 定时器按固定间隔触发；最小化/托盘隐藏时定时器继续运行。
- 候选范围：**仅 state 中已同步的存档**；本地文件指纹与 state 不一致才加入备份队列。
- 新存档不会自动上传，需先手动备份一次；删除云端存档后 state 移除该 key，自动备份不会重新上传，除非手动再次备份。
- 游戏运行中、无变化、当前队列忙时自动跳过或延后重试；自动任务错误只写日志不弹窗。
- 一次自动备份完成后按间隔重新安排下一次定时器。

### 删除云端存档
- 第 1 步原生警告框（说明只删云端副本、本地不动）。
- 第 2 步应用内模态框，必须输入完整存档名称；支持「复制存档名」、右键粘贴/清空/全选；输错/取消会记录日志并中止。
- 成功删除后从 manifest 移除对应项，提交 `[delete-cloud]` 并推送，更新 state；本地存档不变。

### 串行任务队列
- 所有后台操作通过 `_run_async` 入队；忙时追加到队列并提示，不丢弃。
- worker 线程只做 Git/网络/文件操作，通过 `queue.Queue` 回报日志与完成事件；Tk 主线程 `_poll` 消费并更新 UI。
- 空闲时没有轮询定时器；只有任务运行或托盘轮询时才安排 `after`。

### 托盘
- `TrayIcon` 独立线程创建隐藏 Win32 窗口与 `Shell_NotifyIconW` 托盘图标，负责左键/右键菜单。
- 点击动作写入线程安全队列；隐藏状态由 Tk 线程每 250ms 轮询；恢复窗口后移除托盘图标并停止轮询。
- 托盘隐藏时暂停周期性游戏状态探测；自动备份任务触发前仍会实时检测游戏进程。

## 5. UI 性能约束

- 存档卡片按 key 复用，仅在存档集合变化时重建；选中仅切换边框，不重设全部子控件颜色。
- 图标按 (存档 key, 尺寸, icon.png mtime) 缓存；无自定义图标时共享默认草方块。
- 存档表格缓存上次行数据，仅数据变化时重建 Treeview 行。
- 视图懒加载：首次切换到某页才创建控件；概览页是启动唯一构建的视图。
- 存档统计按刷新周期缓存；文件统计采用 `os.scandir`，避免 Path 对象与排序开销。
- 所有 Git/网络/历史加载都在后台线程；UI 线程不做阻塞 IO。
- 构建时排除 Pillow/numpy 等无关模块，运行时无第三方 Python 依赖。

## 6. 测试与验证

- `tests/e2e.py`：隔离 `LUDUS_HOME` + 临时游戏目录 + 本地 bare remote，覆盖初始化、备份、历史、恢复、冲突、冲突副本、UI 冒烟、删除云端及本地文件完好。
- `tests/test_queue.py`：首任务运行中立即提交第二个删除，断言两者均成功且本地存档保留。
- `tests/test_auto_backup.py`：无变化跳过、有变化单次提交、游戏运行跳过并在退出后恢复、删除云端的世界不被自动回传、间隔校验、禁用停表、托盘隐藏与左键恢复。
- `tests/test_cloud_restore.py`：上传后删除本地存档目录，验证 `list_worlds` 为空但云端列表仍显示、UI 标记「本地缺失」、点击恢复后原位置文件逐字节还原；再次删除后服务层恢复同样成功。

## 7. 后续（Rust + Slint 迁移约束）

- UI 替换为 Slint，核心改用 Rust 实现；保留相同的 GitHub 仓库数据布局、配置语义与安全约束（DPAPI、无明文 Token、冲突保护、自动备份仅已同步存档）。
- 启动与常驻目标：原生单 exe、无 Python/Tcl 运行时、低内存、无空闲忙轮询。
