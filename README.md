# Ludus · 游戏存档备份工具

Ludus 是一个基于 **Git 私有仓库** 的 Windows 游戏存档备份工具。目前支持 Minecraft Java 世界（包括官方启动器、PCL2 / HMCL 版本隔离，以及 Prism / MultiMC / Modrinth App / ATLauncher / CurseForge 实例布局），核心与数据模型面向后续扩展更多游戏存档。GitHub 仓库可直接用 Token 自动创建；也支持 GitLab、Gitea、自建 HTTP(S)/SSH 远端或本地 bare 仓库。

English overview: [README.en.md](README.en.md).

当前版本：**0.7.5**（Rust + Slint 原生桌面应用 + `ludus-cli` 命令行工具，无 Python 运行时）。0.7.5 改进保留策略设置：GFS 输入改为「最近 [日] 天 · [周] 周 · [月] 月」并在下方显示当前策略的动态说明，修复自动备份提示被裁切。0.7.4 完成开源准备：项目以 GPL-3.0-only 发布，新增侧栏「关于 Ludus · 许可证」法律声明对话框，安装包与绿色版附带 `LICENSE` 与第三方依赖说明；发布仓库 `XJungit/ludus` 已公开，更新检查可匿名访问。0.7.3 修复「测试连接」无可见反馈的问题：成功时弹出「连接成功」对话框（显示仓库、分支、远端 HEAD 或提示远端为空），并在设置页凭据区域保留一行连接结果；失败时弹出「连接失败」对话框并在卡片内显示失败原因。此前成功结果只写入概览页的同步日志，设置页看不到。0.7.2 新增任务取消：状态栏在后台任务运行时显示「取消任务」，可清除排队任务并让当前任务在安全点停止；取消只发生在扫描/复制/校验等未破坏阶段，不会中断提交/推送或恢复移动，已提交的内容不会被撤回。0.7.1 补强自动更新与根目录接入：更新检查/下载可使用已保存的 GitHub Token（或环境变量 `LUDUS_UPDATE_TOKEN`）访问当时为私有的发布仓库 `XJungit/ludus` 的 Release（0.7.4 起已公开）；支持把游戏根目录、`.minecraft`、启动器实例、`saves` 或存档文件夹拖入主窗口加入根目录列表（确认后点击保存设置生效）。0.7.0 是 P1「接入与可维护性」版本：通用 Git 远端与 GitHub 私有仓库一键创建、无头 CLI（`status/list/scan/backup/snapshots/restore/verify/prune/gc/test/diagnostics/repo-create/update-check`，支持 `--json`）、快照文件级对比、脱敏诊断导出、基于 GitHub Release 资产 SHA-256 的应用内更新、便携模式、卸载时询问是否删除应用数据、自动发现更多启动器。0.6.0 是 P0「备份可靠性与性能」版本：逐文件 SHA-256 扫描缓存与 v3 指纹（24 小时深度重读兜底）、`session.lock` 探测与退出世界后自动备份（静默 3 秒、最多等 45 秒、失败 1 分钟后重试）、文件监听与定时兜底、复制读回校验与逐文件清单、恢复前校验、备份前预检、GFS/按天/固定/全部保留策略、置顶保护与清理预览、本地空间回收。0.5.x 完成：增量复制/跳过未变化存档、单实例保护、历史清理与仓库瘦身、后台扫描、内容指纹、CI 发布自动化、发布体积调优、新图标与侧边栏界面重设计。Python + Tkinter 的 0.3.1 版本保留在仓库中，作为功能参考与回归基线。

## 特性

- **保留策略文案与布局（0.7.5）**：GFS 输入改为「最近 [日] 天 · [周] 周 · [月] 月」，下方动态说明各窗口的保留规则（今天的全部快照保留；最近 N 天每天、N 周每周、N 月每月各保留最新 1 个；周/月填 0 跳过该层）。「按天」也显示动态说明；修复自动备份说明文字在卡片右侧被裁切的问题。
- **开源与许可证（0.7.4）**：项目以 **GPL-3.0-only** 发布（[LICENSE](LICENSE)）。侧栏新增「关于 Ludus · 许可证」对话框，显示版权声明、无担保声明、GPLv3 说明及许可证/源码链接；安装包与绿色版附带 `LICENSE.txt` 与 `THIRD_PARTY_NOTICES.md`。发布仓库 `XJungit/ludus` 公开，更新检查无需 Token；Token 仍可用于私有 fork 或更高 API 限额。
- 自动发现存档：`saves/`、`versions/<版本>/saves/`、`instances/<实例>/.minecraft/saves/`、`instances/<实例>/saves/`、Modrinth `profiles/<配置>/saves/`；默认根目录覆盖 `%APPDATA%\.minecraft`、PrismLauncher、MultiMC、ModrinthApp、ATLauncher、CurseForge 与 `%USERPROFILE%\.minecraft` 等实际存在的位置。
- **通用 Git 远端（0.7.0）**：仓库可填 `owner/repo`（仅 GitHub，自动补全为 HTTPS）、完整 Git URL（HTTPS/HTTP/SSH/file）或本地 bare 仓库路径；PAT 只发送给 github.com，其他平台使用 Git 凭据管理器或 SSH。设置页「创建私有仓库」会用已保存的 GitHub Token 创建私有仓库并回填名称（支持个人账号或 `owner/repo` 指定的组织）。
- **命令行工具 `ludus-cli.exe`（0.7.0）**：与 GUI 共用同一核心与数据目录；默认输出中文文本，`--json` 输出结构化结果；`prune` 默认只预览，`--apply` 才执行；`verify` 失败退出码为 1、参数错误为 2。
- **快照对比（0.7.0）**：历史快照页选中非最早的一条后点击「对比上一快照」，列出该存档两个快照之间的新增/修改/删除/重命名文件。
- **脱敏诊断导出（0.7.0）**：设置页「导出诊断」把版本/系统信息、脱敏配置、最近 JSONL 日志和存档统计写到数据目录 `diagnostics/`；不包含 Token、仓库地址、用户目录或存档绝对路径，不自动上传。
- **应用内更新（0.7.0，0.7.1 增强）**：设置页「检查更新」读取 GitHub 最新 Release，只选择 `Ludus-Setup-*.exe` 安装包；优先匿名请求；也可使用已保存的 GitHub Token（或 `LUDUS_UPDATE_TOKEN`）调用 GitHub API，以访问私有 fork 或提高 API 限额。发布仓库 `XJungit/ludus` 现已公开，更新检查无需 Token；Token 无权限或无效时回退匿名请求。API 限流时回退到发布页并读取 `<安装包>.sha256` 校验文件。下载时流式校验 GitHub Release API 公布的 `sha256:` 资产摘要（校验失败会删除文件并拒绝安装），校验通过后由用户确认并静默启动安装器。**当前版本未做 Authenticode 代码签名，也没有 Ed25519 独立签名**；Windows 可能提示未知发布者，请仅从官方仓库 `XJungit/ludus` 更新。
- **拖放添加根目录（0.7.1）**：把游戏根目录、`.minecraft`、启动器实例目录、`saves` 或存档目录拖到窗口，会自动识别实际游戏根目录并加入设置页列表；必须在设置页点击「保存设置」才会写入配置。启动器实例（含 `.minecraft`）会自动映射到实例内的 `.minecraft`。
- **测试连接反馈（0.7.3）**：设置页「测试连接」会使用当前表单中尚未保存的仓库/分支/Token 进行连接验证。成功后弹窗显示仓库、分支与远端 HEAD（空仓库则提示首次备份会创建首个提交），并在 Token 状态下方保留「✓ 连接成功：…」；失败时弹窗标题为「连接失败」，卡片内保留「✗ 连接失败：…」，同时提供更明确的错误原因。
- **任务取消（0.7.2）**：单 worker 任务队列支持协作取消。状态栏显示「取消任务」按钮：排队中的任务立即移除；正在运行的备份/恢复/校验/清理/下载任务在下一个安全检查点返回「已取消」（勾选「退出世界后自动备份」触发的静默任务只写日志）。取消不会在 Git 提交/推送或恢复移动文件夹阶段生效，以保证不留下半提交或半恢复状态；未提交的仓库临时副本会在下次操作时重新同步。
- **便携模式与卸载（0.7.0）**：在 `Ludus.exe` 同目录创建空文件 `portable.flag`，所有数据改存到同目录 `LudusData\`（`LUDUS_HOME` 仍优先）；安装版卸载完成后会询问是否删除 `%LOCALAPPDATA%\Ludus`，明确说明不会删除游戏存档与远端仓库，默认保留。
- Git 内容寻址增量备份，每次备份一个 commit；未变化文件不重复上传。
- **增量复制与跳过未变化存档**：只复制大小或修改时间变化的文件，未变化文件保留原修改时间，并自动清理仓库副本中已被删除的文件；已同步且内容指纹未变的存档直接跳过复制和提交。
- **内容指纹与扫描缓存（0.6.0）**：v3 指纹基于排序后的相对路径、长度和逐文件 SHA-256；逐文件缓存 `{size, mtime, sha256}` 保存在 `scan_cache.json`，自动检查只对新增/变化文件重算哈希，每 24 小时或手工深度扫描会全量重读兜底，能发现大小与 mtime 未变但内容已变的文件。旧的 v2 指纹会在下一次备份时无损迁移（只补写清单，不产生多余存档提交）。
- **退出世界后自动备份（0.6.0）**：用 Win32 `LockFileEx` 非破坏性探测 `session.lock` 判断世界是否被占用；锁释放后等待文件静默 3 秒（最多等 45 秒，仍不稳定则 1 分钟后重试）再触发检查。逐世界判断，正在被游戏占用的存档会单独跳过，其余已同步存档仍可备份；文件监听（`notify`）在无事件时跳过定时扫描，10 分钟兜底扫描。
- 远端冲突保护：其他设备更新过远端时中止备份，或保存冲突副本，绝不静默覆盖。
- 历史快照与恢复：恢复到同级新目录，或替换现有存档（替换前自动把旧存档备份为 `<名称>_backup_<时间戳>`）。
- **保留策略与清理预览（0.6.0）**：设置页显示仓库大小，支持「最近 N 个 / 按天 / GFS（日/周/月分层）/ 全部」四种策略，设置页显示当前策略的动态说明；点击「清理旧历史」会先从远端预览将删除的快照并确认，再重写本地/远端历史并执行 `git gc`，清理前要求本地与远端一致且没有未推送提交。
- **快照保护与备注（0.6.0）**：历史快照可置顶保护（清理时永不删除）和添加本地备注；保护状态与备注保存在本机 `state.json`，清理重写后自动映射到新的提交。
- **备份校验（0.6.0）**：复制时流式校验 SHA-256 并在写完后读回比对；每个世界每次备份写入 `.ludus/manifests/<hash>.json` 逐文件清单；恢复前校验解压内容与清单一致；设置页「验证最新备份」执行 `git fsck --full` 并逐文件比对清单。
- **备份前预检（0.6.0）**：检查世界目录/`level.dat`、不可读文件、仓库是否位于存档目录内、剩余磁盘空间（存档大小 + 2 GB 安全余量）；根目录整体消失（如 U 盘拔出）时只告警一次，不会删除任何云端/本地记录。
- **云端存档独立列表**：「云端存档」标签页直接读取 Git 远端仓库，不依赖本地文件；即使本地存档被删或丢失，也能在列表中看到并一键恢复。本地原目录不存在时直接恢复回原位置；若原目录仍在则另存为 `_restored_时间` 新目录，绝不覆盖现有存档。
- 删除云端存档：两次确认（先警告，再输入/复制存档名称）；只删除 Git 仓库中的云端副本，**本地存档不会被删除**。
- **自动备份**：在设置页启用并选择 1–1440 分钟的检查间隔，可选「退出世界后自动备份」；只更新已备份过的存档，新存档需先手动备份一次；无文件变化时不产生提交；出错只写日志不弹窗打断。进程检测会确认 `javaw.exe` 是否加载了 LWJGL，仅打开 HMCL 启动器不算 Minecraft 运行；自动备份按世界锁逐项判断，不再因为检测到某个 Minecraft 进程就整体跳过。
- **后台扫描**：存档统计、修改时间与指纹计算移出 UI 线程，由后台 worker 执行；刷新时保留旧列表，空列表在首次加载时显示「正在扫描存档...」。
- **单实例保护**：再次启动 Ludus 会唤醒已有窗口并退出新进程，避免两个实例同时写配置、状态和本地 Git 仓库。
- **托盘后台**：关闭窗口或点击「隐藏到托盘」后在系统托盘继续运行并执行自动备份；左键恢复，右键菜单可打开主界面、立即检查并备份、退出。
- **串行任务队列**：快速连续操作（例如连续删除两个云端存档）会按顺序全部执行，不再丢弃后续请求；状态栏显示当前任务与队列数量。
- GitHub PAT 使用 Windows DPAPI 加密保存，仅当前 Windows 用户可解密；Rust 版通过 Git 环境配置（`GIT_CONFIG_COUNT`）传递认证头，不写入仓库配置、URL 或命令行参数。
- 存档图标：优先显示存档目录自带的 `icon.png`（缺失或损坏时回退内置草方块图标）；切换到不同存档时右侧详情图标同步切换。
- 时间信息：概览卡片、右侧详情和「本地存档」列表显示存档修改时间（取存档目录内非忽略文件的最新修改时间）与最近备份时间（未备份显示「从未备份」）。
- 深色桌面界面（Slint 1.19，软件渲染 + winit）、Per-Monitor DPI 支持、后台线程执行所有 Git/网络操作。
- 图标变更后若任务栏仍显示旧图标，可删除 `%LOCALAPPDATA%\Microsoft\Windows\Explorer\iconcache_*.db` 并重启资源管理器（Explorer），或重新固定任务栏图标。
- **界面重设计（0.5.1）**：左侧边栏导航 + 品牌区；近黑中性色表面（`#0A0C11`–`#1C212B`）靠明度差与发丝描边（白色约 5–8%）分层；主要按钮为近白（`#EDF1F6`）配深字，青绿（`#2BE7C7`）仅用于选中指示、链接与状态点睛；统一圆角、留白与字号层级；设置页两栏布局；重绘应用图标（近黑圆角底 + 三层渐亮快照条与柔光）。

## 安装与构建

### 运行成品

- 安装包：`dist/installer/Ludus-Setup-0.7.5.exe`（Inno Setup，向导可选安装目录，安装前显示 GPLv3 许可证页，自带卸载器；同时安装 `Ludus.exe`、`ludus-cli.exe`、`LICENSE.txt` 与 `THIRD_PARTY_NOTICES.md`）。
- 默认安装目录由 Inno Setup 的 `{autopf}` 决定（普通用户安装为 `%LOCALAPPDATA%\Programs\Ludus`），可在向导中修改；桌面快捷方式与开始菜单项名为 `Ludus`。
- 绿色版：`dist/Ludus-Rust/Ludus.exe`、`dist/Ludus-Rust/ludus-cli.exe`，并附带 `LICENSE` 与 `THIRD_PARTY_NOTICES.md`。
- 用户端无需安装 Python 或 Rust 运行时；备份功能需要系统 `git.exe`（Git for Windows）。
- 程序为 `Ludus.exe` 与 `ludus-cli.exe`（0.7.5 体积见下文「发布体积调优」）。

### 从源码运行 / 重新构建（Rust 0.7.5）

要求：Windows 10/11 x64、Rust 1.85+（本机验证 rustc/cargo 1.101.0，MSVC 工具链）、Git 2.56+。构建安装包另需 Inno Setup 6.7+（本机 `ISCC.exe` 位于 `%LOCALAPPDATA%\Programs\Inno Setup 6`）。

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --test rust_core          # 隔离临时 LUDUS_HOME / 本地 bare remote
cargo test --lib                     # GitHub 版本比较/仓库名解析等单元测试
cargo run --release                  # 从源码启动 GUI
cargo run --release --bin ludus-cli -- --help   # 从源码运行 CLI
cargo build --release                # 生成 target\release\Ludus.exe 与 ludus-cli.exe
pwsh .\build-rust.ps1                 # 发布构建 + Inno Setup -> dist\installer\Ludus-Setup-0.7.5.exe
```

依赖通过 crates.io 获取（`Cargo.lock` 已提交）；UI 由 `ui/app.slint` 在构建时编译并嵌入可执行文件，图标、版权与 0.7.5 版本资源由 `build.rs` 写入；`build.rs` 声明了 `cargo:rerun-if-changed=ui/app.slint`、`assets/app.ico`、`assets/app.png`，任一 UI 或图标变更都会重跑资源嵌入。发布配置使用 `opt-level = "z"`、fat LTO、`codegen-units = 1`、`panic = "abort"` 与 strip。

### CI 与发布自动化

`.github/workflows/ci.yml` 在推送到 `main`、Pull Request 和手动触发时运行：

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --lib` 与 `cargo test --test rust_core -- --test-threads=1`（其中包含 CLI 冒烟测试）
- 安装 Inno Setup 并执行 `build-rust.ps1`，上传 `dist/installer/Ludus-Setup-*.exe` 为构建产物

工作流默认权限为只读 `contents: read`，第三方 Action 固定到完整提交 SHA；只有 `v*` tag 触发的独立 release job 才申请 `contents: write` 并创建 GitHub Release（`GH_REPO` 显式指定仓库，不依赖 checkout 凭据）。推送形如 `v0.7.5` 的 tag 时会自动发布安装包与 `.sha256` 校验文件（更新检查依赖 Release 资产自动生成的 `sha256:` 摘要）。

### Python 0.3.1 基线（保留）

```powershell
python -m ludus.main --gui           # 启动旧版桌面窗口（也可 --help 查看 CLI）
python -m ludus.main list            # 命令行列出存档
& .\build.ps1                          # PyInstaller + Inno Setup -> dist\installer\Ludus-PySetup-0.3.1.exe
```

要求 Python 3.12+（本机验证 3.14.7）；构建另需 PyInstaller 6.x。旧版 CLI 仍可用于脚本化操作。

## 使用说明（CLI）

`ludus-cli` 使用与 GUI 相同的 `config.json` / `state.json` 和数据目录（`LUDUS_HOME`、便携模式或 `%LOCALAPPDATA%\Ludus`），可用于无界面环境或计划任务。退出码：0 成功、1 运行失败或校验未通过、2 参数错误；进度写到标准错误，加 `--json` 时结果 JSON 写到标准输出。

```powershell
ludus-cli status
ludus-cli --json list --cloud
ludus-cli scan --deep
ludus-cli backup --all
ludus-cli backup --world "Alpha" --force
ludus-cli snapshots --world "Alpha" --limit 20
ludus-cli restore --world "Alpha" --commit <SHA>
ludus-cli restore --world "Alpha" --replace
ludus-cli verify
ludus-cli prune --mode gfs --daily 7 --weekly 4 --monthly 12   # 只预览
ludus-cli prune --apply                                        # 按已保存策略清理
ludus-cli gc
ludus-cli test
ludus-cli diagnostics
ludus-cli repo-create my-world-vault --save
ludus-cli update-check
```

- `--world` 可填存档名称（唯一时）或 key；本地不存在的云端存档可被 `snapshots/restore/verify` 识别（`restore --replace` 必须本地存在）。
- `backup` 默认备份全部本地存档；检测到存档 `session.lock` 被占用时拒绝，确需强制加 `--force`（同时跳过 Minecraft 运行检查）。
- `prune` 不给 `--apply` 时只预览、不改写历史；`--mode/--keep/--daily/--weekly/--monthly` 可临时覆盖配置中的保留策略；预览与清理都要求本地与远端一致。
- `restore` 默认恢复到同级新目录；`--replace` 会先把原存档备份为 `<名称>_backup_<时间戳>`。`verify` 的 JSON 含 `ok` 字段，失败时退出码 1。
- `diagnostics` 仅本地脱敏导出；`repo-create` 仅支持 GitHub，`--save` 会把新仓库写入配置。`update-check` 可匿名访问公开的 `XJungit/ludus` Release；也支持已保存的 GitHub Token（或 `LUDUS_UPDATE_TOKEN`），用于私有 fork 或更高 API 限额。

## 使用说明（GUI）

1. 首次启动进入「设置」：填写 Git 仓库（GitHub 的 `owner/repo`、完整 Git URL 或本地 bare 路径）、分支、游戏根目录；点「测试连接」「保存设置」。使用 GitHub 时填写 Token（Fine-grained PAT，仅授予目标仓库 Contents 读写）；使用 GitLab/Gitea 等平台时留空 Token，改用系统 Git 凭据管理器或 SSH。设置页「创建私有仓库」可用已保存的 GitHub Token 自动创建私有仓库。
2. 回到「存档库」：选择本地存档后可立即备份、查看历史/恢复、打开本地目录或删除云端存档。
3. 「本地存档」支持多选后「备份选中」；「云端存档」显示 Git 远端的所有存档，并明确标记本地存在/本地缺失。即使本地存档丢失，也可在「云端存档」中选中后点击「从云端恢复到本地」。
4. 自动备份：在设置页勾选「启用自动备份」，填写间隔分钟数并保存；可同时勾选「退出世界后自动备份」。启用后每 N 分钟检查一次已同步存档的本地变化，有变化才执行备份；正在被游戏占用的世界会被跳过，世界关闭并静默 3 秒后也会自动触发检查。窗口最小化或隐藏到托盘后仍会继续。
5. 托盘：在设置中可选「关闭窗口时隐藏到托盘」；也可随时点击顶部「隐藏到托盘」。右键托盘图标可「打开主界面 / 立即检查并备份 / 退出 Ludus」。
6. 若关闭了「关闭窗口时隐藏到托盘」，关闭窗口将直接退出程序；自动备份随之停止。
7. 清理旧历史：在「设置」页「仓库维护」区域查看仓库大小，选择保留策略（最近 N / 按天 / GFS / 全部）并填写参数，点击「清理旧历史」先预览将删除的快照，确认后执行。该操作会**重写 Git 历史并强制推送**，其他设备下次同步可能需要手动处理；建议在本地与远端已完全同步、且没有未推送提交时使用。受保护（★）的快照不会被删除。
8. 校验与回收：设置页「验证最新备份」检查远端最新快照的 Git 完整性和逐文件哈希；「回收本地空间」执行本地 `git gc`（远端 GitHub 的垃圾回收由服务端决定）。
9. 快照保护与备注：在「历史快照」页选中快照后点击「保护此快照」或「编辑备注」。备注与保护只保存在本机，不会写入 Git 仓库。
10. 快照对比：在「历史快照」页选中除最早一条以外的快照，点击「对比上一快照」，查看该存档相对更早一条快照的文件级差异。
11. 检查更新：设置页「检查更新」会查询 GitHub 最新 Release 并显示版本与安装包大小；确认后下载并按 Release 资产的 SHA-256 摘要校验，再点击「退出并安装」。安装程序会关闭 Ludus 并静默安装；未做代码签名，Windows 可能提示未知发布者。
12. 导出诊断：设置页「导出诊断」在数据目录 `diagnostics/` 生成脱敏 JSON；文件只保存在本机，可手动附在问题反馈中。

## 数据与迁移

- 数据目录：`%LOCALAPPDATA%\Ludus`（本地 Git 工作库、`config.json`、`state.json`、`scan_cache.json`、`logs/`、`diagnostics/`、`updates/`）。
- 0.5.x、0.4.x 与 0.3.1 共用同一数据目录与文件格式：配置键、`state.json`、`manifest.json`、Git 仓库布局（`worlds/<root_slug>/<instance>/<name>`）完全兼容；从旧版本升级不会迁移或丢失数据。
- 0.6.0 的 `state.json` 指纹为 `v3:`（逐文件 SHA-256 缓存）；从 0.5.x 的 `v2:` 升级后，首次备份会把旧的已同步存档重新做一次增量比对并补写 `.ludus/manifests/` 校验清单，不改变世界内容；旧版元数据指纹仍会自动迁移，不会触发多余备份。
- 0.6.0 新增 `scan_cache.json`（逐文件哈希缓存，可安全删除，删除后下次扫描全量重算）与 `logs/ludus.log`（JSONL 滚动日志，不自动上传）。
- 0.7.0 新增 `diagnostics/`（手动导出的脱敏诊断 JSON）、`updates/`（已校验并等待安装的更新包，可安全删除）。
- 0.7.1 支持环境变量 `LUDUS_UPDATE_TOKEN` 覆盖自动更新使用的 Token（仅用于读取 GitHub Release 与下载校验，不会写入日志或诊断）。
- **便携模式**：在 `Ludus.exe` 同目录放置空文件 `portable.flag`，数据目录改为 `LudusData\`（位于 exe 同目录）；`LUDUS_HOME` 环境变量仍然优先。安装版卸载时只会询问是否删除 `%LOCALAPPDATA%\Ludus`，不会触碰 `LudusData` 或任何游戏存档；如果使用便携模式，可手动删除 `LudusData`。
- 兼容旧版本：首次运行 Ludus 时，如果新目录不存在而旧目录 `%LOCALAPPDATA%\MCCloudSave` 存在，会自动将旧目录重命名为 `Ludus`（失败则继续使用旧目录），保留原有 Token 与同步状态。
- 可用环境变量 `LUDUS_HOME` 指定数据目录（测试用）；兼容读取旧变量 `MC_CLOUD_SAVE_HOME` 与 `MC_CLOUD_SAVE_TOKEN`。
- Token 只存在本机 `config.json` 的 DPAPI 密文中，不会进入 Git 仓库、日志或源码。

## 测试

```powershell
cargo test --test rust_core            # Rust 0.7.5 核心：兼容性/备份/恢复/冲突/删除云端/DPAPI/缓存/校验/保留策略/对比/诊断脱敏/CLI
cargo test --lib                       # GitHub 版本比较与仓库名解析
python tests/e2e.py                    # Python 0.3.1 端到端（隔离临时 HOME 与本地 bare remote）
python tests/test_queue.py             # 快速连续删除两个云端存档：必须全部完成
python tests/test_auto_backup.py       # 自动备份变化检测、跳过规则、删除后不回传、托盘恢复
python tests/test_cloud_restore.py     # 删除本地存档后仍可从云端列表看到并恢复（UI + 服务）
```

`tests/rust_core.rs` 的 10 个集成测试串行运行，全部使用临时 `LUDUS_HOME` 和本地 bare remote，不读写真实云端仓库：

- `compatibility_and_core_flow`：root_slug/DPAPI 兼容、备份与无变化跳过、修改时间/备份时间相关流程、历史恢复、云端缺失恢复、冲突保护与冲突副本、删除云端不动本地、自动备份间隔校验、`close_to_tray`。
- `content_fingerprint_and_incremental_copy`：v3 内容指纹、同大小同 mtime 内容变更检测、旧指纹迁移、增量复制保留未变文件 mtime、删除文件清理、`session.lock` 排除。
- `legacy_migration_and_history_prune`：旧元数据指纹迁移不触发候选、5 个提交清理为 2 个、tree 一致、`removed == 3`、state 更新、清理后仍可继续备份。
- `scan_cache_reuses_hashes_and_deep_check_catches_metadata_preserving_changes`：首次全量读取、后续复用缓存、强制深度重读能发现大小与 mtime 未变的内容变化。
- `retention_policies_and_protection`：fixed/daily/GFS/all 策略与置顶保护。
- `generic_remotes_and_auth_scope`：远程 URL 解析、仅 github.com 使用 PAT、Git 错误归类、未加锁 `session.lock` 不误报。
- `verification_protection_and_policy_prune`：清单入库、verify 校验、保护快照在预览与重写后保留、清理后校验与 GC。
- `snapshot_diff_and_diagnostics_redaction`：两次备份间的文件级 diff（排除清单等非世界文件）、诊断导出脱敏（Token/仓库/根目录/用户路径替换为 `<已隐藏>`，存档名匿名化）。
- `cli_status_json_and_usage_errors`：CLI `--json status` 输出与版本、未知参数退出码 2 和 JSON 错误结构。
- `cancellation_stops_before_mutation_and_can_be_cleared`：取消标记阻止备份推送、文件复制在首项即停止，清除标记后同一作用域可正常完成。

所有测试都设置 `LUDUS_HOME` 指向临时目录，不会读写真实云端仓库。CI 配置见 `.github/workflows/ci.yml`。

## 性能（本机实测）

### 发布体积调优（0.5.0）

同一台机器、相同隔离数据（本地 bare remote、自动备份关闭），每个构建 4 次启动取中位；启动时间为进程创建到窗口可见（10 ms 轮询），内存为稳定 2.5 秒后的数值。

| 配置 | exe 体积 | 启动中位 | 空闲工作集 | 空闲私有内存 |
|---|---:|---:|---:|---:|
| 0.4.2（`opt-level=3` + thin LTO） | 11.82 MB | 109 ms | 34.22 MB | 14.05 MB |
| 0.5.0 试验（`opt-level="s"` + fat LTO） | 9.17 MB | 94 ms | 33.78 MB | 14.15 MB |
| **0.5.0 采用（`opt-level="z"` + fat LTO）** | **8.49 MB** | **79 ms** | **33.66 MB** | **14.15 MB** |

采用 `z` + fat LTO 后：exe 体积较 0.4.2 缩小 28.3%，安装包从 6.48 MB 降到 5.58 MB（-13.9%），启动与内存没有退化。

0.5.1 加入重设计的 Slint 界面与多尺寸新图标后：exe 为 8.59 MB，安装包为 5.71 MB（仍较 0.4.2 小约 27% 与 12%）；0.5.2 为小修补，体积基本不变；0.6.0 加入扫描缓存、校验、文件监听与保留策略后：exe 为 8.81 MB，安装包为 5.76 MB；0.7.0 加入命令行工具、GitHub 客户端（reqwest + native-tls）、更新与诊断后：`Ludus.exe` 为 9.31 MB，`ludus-cli.exe` 为 1.36 MB，安装包为 6.17 MB；0.7.1 加入 Token 更新与拖放根目录后体积基本不变（9.31 / 1.36 / 6.17 MB）；0.7.2 加入任务取消后为 9.32 / 1.37 / 6.17 MB；0.7.3 加入连接测试反馈后为 9.33 / 1.37 / 6.17 MB；0.7.4 加入 GPL 许可页与「关于」对话框后为 9.33 / 1.37 / 6.20 MB；0.7.5 保留策略界面调整后为 9.35 / 1.37 / 6.21 MB。

### Python 0.3.1 vs Rust 0.4.0（历史基线）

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
- GitHub 仓库建议保持 <1GB；0.5.0 可在设置页按保留最近 N 个快照清理历史并执行 `git gc`。清理会重写历史并强制推送，请先确认本地与远端已同步、无未推送提交，并注意其他设备后续需要重新同步。
- 备份时若检测到 Minecraft（加载了 LWJGL 的 `javaw.exe`）仍在运行，手动备份会要求确认；自动备份会按 `session.lock` 逐世界跳过被占用的存档，其余已同步存档仍可备份。仅打开 HMCL 启动器不会阻止备份。
- 备份前会预检剩余空间（存档大小 + 2 GB）；磁盘不足、文件不可读或仓库位于存档目录内部时会中止并给出原因。
- 清理策略「按天」保留最近 N 天内的全部快照，更早的每天保留最新一个；「GFS」按日/周/月分层：今天的全部快照保留，最近 N 天每天保留最新 1 个、最近 N 周每周保留最新 1 个、最近 N 月每月保留最新 1 个（周/月填 0 表示跳过该层）；置顶快照始终保留。
- 历史清理不保留旧 commit 的单独对象，清理后的提交历史更短；需要保留完整历史的用户请勿使用该功能或先另建仓库归档。
- 0.7.5 提供 GUI 与 `ludus-cli`；自动更新使用 GitHub HTTPS + Release 资产 SHA-256 摘要校验，但应用尚未做 Authenticode 代码签名，也没有独立 Ed25519 签名。发布仓库 `XJungit/ludus` 已公开，更新检查可匿名访问；Token（或 `LUDUS_UPDATE_TOKEN`）仍可选用于私有 fork 或更高 API 限额。
- 0.7.5 的界面文案仍为中文，尚未完成中英双语切换（英文概览见 [README.en.md](README.en.md)）；GitHub 之外的 Git 平台需要用户自行创建远端仓库，自动建仓仅支持 GitHub。
- 0.7.5 的任务取消只能在安全检查点生效：长时间未返回的 Git 传输、fsck 或系统目录移动会等待当前步骤完成；不会强行终止子进程。
- 历史清理会重写提交历史，请先阅读上文说明；取消任务不能撤回已经完成的提交或推送。
- 目前只支持 Minecraft Java 世界的存档发现与进程检测；其他游戏支持属于后续扩展范围。

## 架构

详见 [ARCHITECTURE.md](ARCHITECTURE.md)。

## 许可证与开源

Ludus 以 **GNU General Public License v3.0 only（GPL-3.0-only）** 发布，详见 [LICENSE](LICENSE)。

- 你可以自由使用、研究、修改和再分发 Ludus；分发修改后的版本或二进制时须遵守 GPLv3，包括提供对应源代码、保留版权与许可证声明，并且不得附加额外限制。
- 本程序不提供任何担保，具体条款见 GPLv3 第 15–17 条；应用内「关于 Ludus · 许可证」也显示版权、无担保声明及许可证获取方式。
- 第三方依赖（含按 GPL-3.0-only 选项使用的 Slint 1.19.1）与素材许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
- 参与贡献请阅读 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)；安全问题请按 [SECURITY.md](SECURITY.md) 私密报告。
- 发布仓库：https://github.com/XJungit/ludus 。项目与 Mojang Studios、Microsoft、GitHub 及 Slint 维护者无关；Minecraft 是 Mojang Studios 的商标。
