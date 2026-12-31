$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) { throw "未找到 cargo，请先安装 Rust 工具链（https://rustup.rs）" }
Push-Location $root
try {
  & cargo build --release
  if ($LASTEXITCODE -ne 0) { throw "cargo build --release 失败" }
} finally {
  Pop-Location
}
$exe = Join-Path $root "target\release\Ludus.exe"
if (-not (Test-Path -LiteralPath $exe)) { throw "未找到 $exe" }
$cli = Join-Path $root "target\release\ludus-cli.exe"
if (-not (Test-Path -LiteralPath $cli)) { throw "未找到 $cli" }
$iscc = @(
  "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
  (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $iscc) { throw "未找到 Inno Setup ISCC.exe，请先安装 Inno Setup 6" }
$iss = Join-Path $root "installer\Ludus.iss"
& $iscc $iss
if ($LASTEXITCODE -ne 0) { throw "Inno Setup 编译失败" }
$setup = Join-Path $root "dist\installer\Ludus-Setup-0.7.4.exe"
$portableDir = Join-Path $root "dist\Ludus-Rust"
New-Item -ItemType Directory -Path $portableDir -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination $portableDir -Force
Copy-Item -LiteralPath $cli -Destination $portableDir -Force
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination $portableDir -Force
Copy-Item -LiteralPath (Join-Path $root "THIRD_PARTY_NOTICES.md") -Destination $portableDir -Force
"构建完成：$exe"
"命令行工具：$cli"
"安装包：$setup"