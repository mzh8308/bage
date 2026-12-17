# bageshuo-rs Windows 原生构建 + NSIS 打包（在 Windows + MSVC 环境执行）
# 用法：powershell -ExecutionPolicy Bypass -File packaging\build-windows.ps1

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

Write-Host "==> 检查 Rust toolchain"
rustc --version
cargo --version

Write-Host "==> release 构建（MSVC target，Windows 原生）"
Push-Location $Root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build 失败" }

    $bin = "target\release\bageshuo-rs.exe"
    if (-not (Test-Path $bin)) { throw "未找到 $bin" }
    Get-Item $bin | Select-Object FullName, Length
} finally {
    Pop-Location
}

Write-Host "==> NSIS 打包（需已安装 makensis 并在 PATH）"
$nsis = Get-Command makensis -ErrorAction SilentlyContinue
if ($null -eq $nsis) {
    Write-Warning "未找到 makensis，跳过安装包生成。可手动运行：makensis packaging\installer.nsi"
} else {
    Push-Location $Root
    try { & makensis "packaging\installer.nsi" } finally { Pop-Location }
    Get-ChildItem -Filter "*setup.exe" | Select-Object Name, Length
}

Write-Host "==> 完成"
