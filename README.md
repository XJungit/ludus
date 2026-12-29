# Ludus · 游戏存档备份工具

Ludus 是一个基于 **GitHub 私有仓库** 的 Windows 游戏存档备份工具。目前支持 Minecraft Java 世界（包括 PCL2 / HMCL 版本隔离、Prism 实例和官方启动器布局），核心与数据模型面向后续扩展更多游戏存档。

当前版本：**0.4.2**（Rust + Slint 原生桌面应用，单 exe、无 Python 运行时；包含 0.4.1 存档图标加载与 0.4.2 修改时间/备份时间显示）。Python + Tkinter 的 0.3.1 版本保留在仓库中，作为功能参考与回归基线。

## 特性

- 自动发现存档：`saves/`、`versions/<版本>/saves/`、`instances/<实例>/.minecraft/saves/`。
- Git 内容寻址增量备份，每次备份一个 commit；未变化文件不重复上传。
- 远端冲突保护：其他设备更新过远端时中止备份，或保存冲突副本，绝不静默覆盖。
- 历史快照与恢复：恢复到同级新目录，或替换现有存档（替换前自动把旧存档备份为 `<名称>_backup_<时间戳>`）。
- **云端存档独立列表**：「云端存档」标签页直接读取 GitHub 远端仓库，不依赖本地文件；即使本地存档被删或丢失，也能在列表中看到并一键恢复。本地原目录不存在时直接恢复回原位置；若原目录仍在则另存为 `_restored_时间` 新目录，绝不覆盖现有存档。
- 删除云端存档：两次确认（先警告，再输入/复制存档名称）；只删除 GitHub 仓库中的云端副本，**本地存档不会被删除**。
- **自动备份**：在设置页启用并选择 1–1440 分钟的固定间隔；只更新已备份过的存档，新存档需先手动备份一次；检测到 Minecraft 运行或文件无变化时自动跳过；出错只写日志不弹窗打断。
- **托盘后台**：关闭窗口或点击「隐藏到托盘」后在系统托盘继续运行并执行自动备份；左键恢复，右键菜单可打开主界面、立即检查并备份、退出。
- **串行任务队列**：快速连续操作（例如连续删除两个云端存档）会按顺序全部执行，不再丢弃后续请求；状态栏显示当前任务与队列数量。
- GitHub PAT 使用 Windows DPAPI 加密保存，仅当前 Windows 用户可解密；Rust 版通过 Git 环境配置（`GIT_CONFIG_COUNT`）传递认证头，不写入仓库配置、URL 或命令行参数。
- 存档图标：优先显示存档目录自带的 `icon.png`（缺失或损坏时回退内置草方块图标）；切换到不同存档时右侧详情图标同步切换。
- 时间信息：概览卡片、右侧详情和「本地存档」列表显示存档修改时间（取存档目录内非忽略文件的最新修改时间）与最近备份时间（未备份显示「从未备份」）。
- 深色桌面界面（Slint 1.19，软件渲染 + winit）、Per-Monitor DPI 支持、后台线程执行所有 Git/网络操作。

## 安装与构建

### 运行成品

- 安装包：`dist/installer/Ludus-Setup-0.4.2.exe`（Inno Setup，向导可选安装目录，自带卸载器）。
- 默认安装目录：`D:\Software\Ludus`；桌面快捷方式与开始菜单项名为 `Ludus`。
- 用户端无需安装 Python 或 Rust 运行时；备份功能需要系统 `git.exe`（Git for Windows）。
- 程序为单文件 `Ludus.exe`（约 11.8 MB）。

### 从源码运行 / 重新构建（Rust 0.4.2）

要求：Windows 10/11 x64、Rust 1.85+（本机验证 rustc/cargo 1.101.0，MSVC 工具链）、Git 2.56+。构建安装包另需 Inno Setup 6.7+（本机 `ISCC.exe` 位于 `%LOCALAPPDATA%\Programs\Inno Setup 6`）。

```powershell
cargo run --release                  # 从源码启动 GUI
cargo test --test rust_core          # Rust 核心集成测试（隔离临时 HOME / 本地 bare remote）
cargo build --release                # 生成 target\release\Ludus.exe
pwsh .\build-rust.ps1                 # 发布构建 + Inno Setup -> dist\installer\Ludus-Setup-0.4.2.exe
```

依赖通过 crates.io 获取（`Cargo.lock` 已提交）；UI 由 `ui/app.slint` 在构建时编译并嵌入可执行文件，图标与 0.4.2 版本资源由 `build.rs` 写入。

### Python 0.3.1 基线（保留）

```powershell
python -m ludus.main --gui           # 启动旧版桌面窗口（也可 --help 查看 CLI）
python -m ludus.main list            # 命令行列出存档
& .\build.ps1                          # PyInstaller + Inno Setup -> dist\installer\Ludus-PySetup-0.3.1.exe
```

要求 Python 3.12+（本机验证 3.14.7）；构建另需 PyInstaller 6.x。旧版 CLI 仍可用于脚本化操作。

## 使用说明（GUI）

1. 首次启动进入「设置」：填写 GitHub 私有仓库（`owner/repo`）、分支、Fine-grained PAT（仅授予该仓库 Contents 读写），添加游戏根目录；点「测试连接」「保存设置」。
2. 回到「存档库」：选择本地存档后可立即备份、查看历史/恢复、打开本地目录或删除云端存档。
3. 「本地存档」支持多选后「备份选中」；「云端存档」显示 GitHub 远端的所有存档，并明确标记本地存在/本地缺失。即使本地存档丢失，也可在「云端存档」中选中后点击「从云端恢复到本地」。
4. 自动备份：在设置页勾选「启用自动备份」，填写间隔分钟数并保存。启用后每 N 分钟检查一次已同步存档的本地变化，有变化才执行备份；窗口最小化或隐藏到托盘后仍会继续。
5. 托盘：在设置中可选「关闭窗口时隐藏到托盘」；也可随时点击顶部「隐藏到托盘」。右键托盘图标可「打开主界面 / 立即检查并备份 / 退出 Ludus」。
6. 若关闭了「关闭窗口时隐藏到托盘」，关闭窗口将直接退出程序；自动备份随之停止。

## 数据与迁移

- 数据目录：`%LOCALAPPDATA%\Ludus`（本地 Git 工作库、`config.json`、`state.json`）。
- 0.4.x 与 0.3.1 共用同一数据目录与文件格式：配置键、`state.json`、`manifest.json`、Git 仓库布局（`worlds/<root_slug>/<instance>/<name>`）完全兼容；从 0.3.1 升级不会迁移或丢失数据。
- 兼容旧版本：首次运行 Ludus 时，如果新目录不存在而旧目录 `%LOCALAPPDATA%\MCCloudSave` 存在，会自动将旧目录重命名为 `Ludus`（失败则继续使用旧目录），保留原有 Token 与同步状态。
- 可用环境变量 `LUDUS_HOME` 指定数据目录（测试用）；兼容读取旧变量 `MC_CLOUD_SAVE_HOME` 与 `MC_CLOUD_SAVE_TOKEN`。
- Token 只存在本机 `config.json` 的 DPAPI 密文中，不会进入 Git 仓库、日志或源码。

## 测试

```powershell
cargo test --test rust_core            # Rust 0.4.x 核心：备份/历史/恢复/冲突/删除云端/自动备份候选/DPAPI/兼容性
python tests/e2e.py                    # Python 0.3.1 端到端（隔离临时 HOME 与本地 bare remote）
python tests/test_queue.py             # 快速连续删除两个云端存档：必须全部完成
python tests/test_auto_backup.py       # 自动备份变化检测、跳过规则、删除后不回传、托盘恢复
python tests/test_cloud_restore.py     # 删除本地存档后仍可从云端列表看到并恢复（UI + 服务）
```

所有测试都设置 `LUDUS_HOME` 指向临时目录，不会读写真实云端仓库。

## 性能（本机实测，Python 0.3.1 vs Rust 0.4.0）

测试条件：同一台 Windows 机器、2560×1600 / 150% DPI、相同隔离数据（3 个存档、本地 bare remote、自动备份关闭）；启动时间从进程创建到首个可见窗口（10 ms 轮询，5 次）；内存为稳定后工作集/私有字节；CPU 为稳定 9 秒后连续 20 秒采样。

| 指标 | Python 0.3.1（Tkinter） | Rust 0.4.0（Slint） |
|---|---:|---:|
| 程序体积 | 目录 27.0 MB（`Ludus.exe` 1.95 MB + `_internal` 25.0 MB） | 单文件 `Ludus.exe` 11.78 MB |
| 安装包 | 11.56 MB | 6.47 MB |
| 首次启动 | 627 ms | 212 ms |
| 后续启动（4 次中位数） | 265 ms（251–265） | 140 ms（127–155） |
| 空闲工作集 | 42.6 MB（42.5–43.1） | 34.1 MB（34.0–34.1） |
| 空闲私有内存 | 21.5 MB | 14.0 MB |
| 访问全部页面后工作集 / 私有 | 45.8 / 24.3 MB | 39.8 / 16.4 MB |
| 空闲 CPU（单核 20 秒均值） | 0.156%（0.078–0.234） | 0.078%（0–0.156） |

说明：Python 版在 5 次长采样中有 1 次出现空闲单核约 100% 的异常（工作集同时升至 59.3 MB），Rust 版未出现；表中 Python 数值取正常状态的中位数。Python 版依赖 PyInstaller 引导与 Tcl/Tk 运行时，Rust 版无运行时依赖。

## 安全与限制

- Git 仓库使用私有仓库；PAT 建议使用 fine-grained token，仅授予目标仓库 Contents 读写权限，并设置过期时间。
- GitHub 仓库建议保持 <1GB；历史快照会累积 Git 对象，可定期清理旧快照或新建归档仓库。
- 备份时若检测到 Minecraft（`javaw.exe`）仍在运行，手动备份会要求确认，自动备份会直接跳过以避免坏档。
- Rust 0.4.x 目前只提供 GUI；命令行操作请使用保留的 Python 0.3.1 版本。
- 目前只支持 Minecraft Java 世界的存档发现与进程检测；其他游戏支持属于后续扩展范围。

## 架构

详见 [ARCHITECTURE.md](ARCHITECTURE.md)。