# 参与贡献

感谢你愿意改进 Ludus！无论是缺陷报告、文档修正、翻译、界面建议还是代码提交，都欢迎。

## 行为准则

参与本项目即表示你同意遵守 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。请保持尊重、就事论事；不要公开他人的隐私或未脱敏数据。

## 报告问题与提出建议

- 使用 [Issues](https://github.com/XJungit/ludus/issues) 中的模板提交缺陷或功能建议，并先搜索是否已有相同问题。
- **安全漏洞不要公开提交 Issue**，请按 [SECURITY.md](SECURITY.md) 私密报告。
- 提交日志、截图或诊断包前，请移除 Token、密码、私有仓库地址、真实存档路径等敏感信息。
- 本项目只支持 Minecraft Java 存档；其他游戏的存档路径映射属于功能建议。

## 开发环境

- Windows 10/11 x64
- Rust 1.85 或更新版本（stable，含 `rustfmt` 与 `clippy`）与 MSVC 工具链
- Git for Windows（运行时依赖 `git.exe`）
- 仅在构建安装包时需要 Inno Setup 6.7+
- 旧版 Python 0.3.1 基线测试（可选）需要 Python 3；Rust 应用本身不需要 Python

## 构建与测试

为避免占满整机，编译与测试时建议限制并行任务数：

```powershell
$env:CARGO_BUILD_JOBS = "4"
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib
cargo test --test rust_core -- --test-threads=1   # 10 项集成测试，约 80 秒
```

发布构建（生成 `dist\installer\Ludus-Setup-<版本>.exe` 与 `dist\Ludus-Rust\` 绿色版）：

```powershell
$env:CARGO_BUILD_JOBS = "4"
pwsh -NoProfile -ExecutionPolicy Bypass -File .\build-rust.ps1
```

测试统一使用临时 `LUDUS_HOME` 与本地 bare 仓库，不读写用户的真实配置或远端仓库。请勿把真实 Token、存档或私有仓库地址写入测试或示例。

## 代码约定

- Rust 2021；界面使用 Slint（`ui/app.slint` 在编译时生成代码）。
- 优先保证备份/恢复的数据安全：恢复覆盖现有存档前必须备份原目录；生成提交或推送阶段不得被取消打断；任务取消只在安全检查点生效。
- 不要阻塞 UI 线程；耗时操作交给后台 worker，并通过进度日志反馈。
- 保持低内存、低 CPU 占用；新增依赖前请先说明必要性，并确认许可证兼容 GPL-3.0-only。
- 用户可见的错误信息以中文为主；涉及协议、CLI 或配置格式的改动请同时更新 `README.md`、`README.en.md` 与 `ARCHITECTURE.md`。
- 版本号需同步修改 `Cargo.toml`、`build.rs`、`build-rust.ps1` 和 `installer/Ludus.iss`。

## 提交 Pull Request

1. 先创建 Issue 讨论较大的功能或设计改动（除非维护者已确认方向）。
2. Fork 仓库并从 `main` 创建分支，保持每个 PR 聚焦一个主题。
3. 按 [.github/PULL_REQUEST_TEMPLATE.md](.github/PULL_REQUEST_TEMPLATE.md) 填写变更说明与测试记录；界面改动请附截图或录屏。
4. 确保格式检查、Clippy 与测试通过，并说明你在什么 Windows / Git 版本上验证。
5. 提交前确认没有包含 Token、密钥、真实存档或未脱敏日志。

## 许可证

Ludus 以 **GPL-3.0-only** 发布（见 [LICENSE](LICENSE)）。除非另有明确说明，你提交的贡献将按同一许可证授权；提交即表示你有权以该许可证提供你的贡献。第三方依赖与素材的许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
