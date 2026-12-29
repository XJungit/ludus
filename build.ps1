$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$ico = Join-Path $root "assets\app.ico"
if (-not (Test-Path -LiteralPath $ico)) { python (Join-Path $root "make_icon.py") }
$dist = Join-Path $root "dist"
$appDir = Join-Path $dist "Ludus"
if (Test-Path -LiteralPath $appDir) { Remove-Item -LiteralPath $appDir -Recurse -Force }
$pyArgs = @(
  "-m", "PyInstaller", "--noconfirm", "--clean", "--onedir", "--windowed",
  "--optimize", "2", "--noupx",
  "--icon", $ico,
  "--version-file", (Join-Path $root "version_info.txt"),
  "--add-data", "$ico;assets",
  "--exclude-module", "PIL", "--exclude-module", "numpy", "--exclude-module", "pandas",
  "--exclude-module", "matplotlib", "--exclude-module", "scipy", "--exclude-module", "tkinter.test",
  "--name", "Ludus", "--distpath", $dist, "--workpath", (Join-Path $root "build"),
  "--specpath", (Join-Path $root "build"), (Join-Path $root "launcher.py")
)
& python @pyArgs
if ($LASTEXITCODE -ne 0) { throw "PyInstaller 构建失败" }

$iscc = @(
  "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
  (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $iscc) { throw "未找到 Inno Setup ISCC.exe，请先安装 Inno Setup 6" }
$iss = Join-Path $root "installer\Ludus-Python.iss"
& $iscc $iss
if ($LASTEXITCODE -ne 0) { throw "Inno Setup 编译失败" }
$setup = Join-Path $root "dist\installer\Ludus-PySetup-0.3.1.exe"
"构建完成：$appDir\Ludus.exe"
"安装包：$setup"
