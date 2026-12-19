# 每天拉一次网易叭哥说的更新日志（bug.youdao.com/#/changelog 的数据源）和安装包更新源，
# 与本仓 hex-shell/netease-baseline.json 对比。有变化就提交并推送到 main，并在
# %LOCALAPPDATA%\hex\netease-updates.log 记一行。
#
# GitHub Actions 的 runner 在海外连不上 youdao，所以这一步放在本机跑（计划任务
# "Hex NetEase daily check" 每天 09:00 调用本脚本）。
#
# 用法（手动）：powershell -NoProfile -ExecutionPolicy Bypass -File hex-shell\netease-daily.ps1

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot          # 仓库根（本文件在 hex-shell\ 下）
$logDir = Join-Path $env:LOCALAPPDATA "hex"
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$log = Join-Path $logDir "netease-updates.log"
$tmp = Join-Path $env:TEMP "hex-netease-check"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$changelog = Join-Path $tmp "changelog.json"
$installer = Join-Path $tmp "installer.json"
$stamp = Get-Date -Format "yyyy-MM-dd HH:mm:ss"

function Log($line) { Add-Content -Path $log -Value "$stamp $line" -Encoding utf8 }

try {
    $gotLog = $false
    try {
        Invoke-WebRequest -Uri "https://iau-json-store.youdao.com/api/v1/runtime/projects/bageshuo/items?key=changelog" -OutFile $changelog -TimeoutSec 30 -UseBasicParsing
        $gotLog = $true
    } catch { Log "changelog fetch failed: $($_.Exception.Message)" }
    $gotInstaller = $false
    try {
        Invoke-WebRequest -Uri "https://codown.youdao.com/bageshuo/latest-windows.json" -OutFile $installer -TimeoutSec 30 -UseBasicParsing
        $gotInstaller = $true
    } catch { Log "installer fetch failed: $($_.Exception.Message)" }
    if (-not $gotLog -and -not $gotInstaller) { exit 0 }

    $args2 = @((Join-Path $repo "hex-shell\netease_check.py"), "--changelog", $(if ($gotLog) { $changelog } else { "-" }), "--installer", $(if ($gotInstaller) { $installer } else { "-" }))
    $out = & python -I @args2 2>&1 | Out-String
    $changed = $out -match "netease_changed=1"
    Log ("check: " + ($out.Trim() -replace "\r?\n", " | "))
    if (-not $changed) { exit 0 }

    Push-Location $repo
    try {
        # 只提交检查脚本改过的两个文件；仓库里别的未提交改动不碰。
        $files = @("hex-shell/netease-baseline.json", "hex-shell/netease-changelog-latest.json") | Where-Object { Test-Path $_ }
        git add -- $files
        if (git diff --cached --quiet) { Log "changed but nothing staged"; exit 0 }
        git commit -q -m "chore(hex-shell): 记录网易叭哥说更新日志/安装包变化（本机每日检查）"
        git push -q origin HEAD:main
        Log "committed and pushed baseline update"
    } finally { Pop-Location }
} catch {
    Log "error: $($_.Exception.Message)"
    exit 1
}
