# 安全策略

## 支持的版本

安全修复会进入最新的 0.7.x 发布版本；更早的版本通常不再单独修复。请先升级到最新 Release 再复现问题。

## 报告漏洞

**请不要在公开 Issue、讨论或 PR 中披露漏洞细节、利用代码或任何凭据。**

请使用 GitHub 的私密漏洞报告：进入本仓库的 **Security** 页面，点击 **Report a vulnerability**（[直接链接](https://github.com/XJungit/ludus/security/advisories/new)）。如果你无法使用该入口，请先在 GitHub 上联系维护者 [@XJungit](https://github.com/XJungit) 以建立私下沟通渠道。

报告中请尽量包含：

- 受影响的 Ludus 版本、Windows 版本与 Git 版本
- 问题类型与影响（例如：读取/泄露 Token、绕过更新校验、恢复时覆盖非目标目录、命令注入等）
- 最小复现步骤或概念验证，以及必要的脱敏日志
- 你是否愿意在修复发布后公开致谢

**不要发送**真实 GitHub Token、密码、私钥、未脱敏的配置或真实存档。维护者会尽快确认并在修复后协调披露时间。本项目不提供漏洞赏金。

## 安全相关实现与已知限制

- GitHub PAT 通过 Windows DPAPI 加密后保存在 `config.json` 的 `token_enc` 中，仅当前 Windows 用户可解密；Token 不会写入 Git 配置、URL 或命令行参数。
- `LUDUS_UPDATE_TOKEN` 仅用于更新检查与下载；诊断导出与日志会对已知敏感值、仓库地址和用户路径脱敏。
- 自动更新通过 GitHub HTTPS 与 Release 资产摘要（`sha256:`）校验安装包；同时提供 `.sha256` 资产供手工核对。
- **当前版本未做 Authenticode 代码签名，也没有独立的 Ed25519 签名**；Windows 可能提示未知发布者。请只从官方仓库 `https://github.com/XJungit/ludus` 下载安装包，并用 Release 中的 `.sha256` 校验。
- 同机同一 Windows 用户下的恶意程序、已被攻陷的 GitHub 账号、被篡改的远端仓库、用户主动授予的不可信 Git 凭据不在防护范围内。
- 自动建私有仓库仅支持 GitHub；其他 Git 平台需要用户自行创建仓库。

第三方依赖的安全问题请同时参考其上游公告；依赖列表见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
