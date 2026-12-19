# 把网易版 hex.exe 安装成「可应用内更新」的布局（与上游 Setup.exe 的布局一致）：
#   <安装目录>\versions\<version>\hex.exe   （默认安装目录 %APPDATA%\hex；可用 -InstallDir 指定）
#   <安装目录>\current-version              （一行版本号）
#   <安装目录>\install.json                 （direct 安装回执，更新器认这个）
#   %APPDATA%\Microsoft\Windows\Start Menu\Programs\Hex.lnk 与 桌面\Hex.lnk
#
# 用法（在仓库根目录）：
#   powershell -NoProfile -ExecutionPolicy Bypass -File hex-shell\install-netease.ps1 -Exe <hex.exe 路径>
#   powershell -NoProfile -ExecutionPolicy Bypass -File hex-shell\install-netease.ps1 -Release   # 从本仓最新 v* / net-* Release 下载
#   powershell -NoProfile -ExecutionPolicy Bypass -File hex-shell\install-netease.ps1 -Release -InstallDir "D:\Apps\Hex"
#
# 之后 Hex 的更新器（0003 补丁：清单指向本仓 stable-manifest/stable.json）就能自己下载、
# 校验 sha256、放进 versions\<新版本>，点“重启以更新”即可换到新版本。

param(
    [string]$Exe = "",
    [switch]$Release,
    [string]$Repo = "mzh8308/bage",
    [string]$InstallDir = ""
)

$ErrorActionPreference = "Stop"
$support = if ($InstallDir) { $InstallDir } else { Join-Path $env:APPDATA "hex" }
New-Item -ItemType Directory -Force -Path $support | Out-Null

if ($Release) {
    $tmp = Join-Path $env:TEMP "hex-netease-install"
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    $Exe = Join-Path $tmp "hex.exe"
    $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=20" -Headers @{ "User-Agent" = "hex-install" }
    $pick = $rel | Where-Object { ($_.tag_name -like "net-*" -or $_.tag_name -like "v*") -and -not $_.draft } | Sort-Object published_at -Descending | Select-Object -First 1
    if (-not $pick) { throw "no net-* release found in $Repo" }
    $asset = $pick.assets | Where-Object { $_.name -eq "hex.exe" } | Select-Object -First 1
    if (-not $asset) { throw "release $($pick.tag_name) has no hex.exe" }
    Write-Host "downloading $($asset.browser_download_url)"
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $Exe -TimeoutSec 300 -UseBasicParsing
}
if (-not $Exe -or -not (Test-Path $Exe)) { throw "hex.exe not found: $Exe" }
$Exe = (Resolve-Path $Exe).Path

$version = (& $Exe --version | Out-String).Trim().Split(" ")[-1]
if ($version -notmatch '^[0-9A-Za-z.+-]+$') { throw "unexpected --version output: $version" }
$dir = Join-Path $support "versions\$version"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$target = Join-Path $dir "hex.exe"

# 正在运行的旧实例先停掉，否则覆盖不了它的 exe。
Get-Process hex -ErrorAction SilentlyContinue | ForEach-Object { try { $_.Kill() } catch {} }
Start-Sleep -Milliseconds 500

Copy-Item -Path $Exe -Destination $target -Force
Set-Content -Path (Join-Path $support "current-version") -Value "$version" -Encoding ascii -NoNewline
$receipt = [ordered]@{
    app     = "hex"
    artifact = "desktop"
    channel = "stable"
    method  = "direct"
    root    = $support
}
[IO.File]::WriteAllText((Join-Path $support "install.json"), ($receipt | ConvertTo-Json), (New-Object System.Text.UTF8Encoding($false)))

# 开始菜单快捷方式（更新器换版本时会把它改指向新版本）。
$programs = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
New-Item -ItemType Directory -Force -Path $programs | Out-Null
$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut((Join-Path $programs "Hex.lnk"))
$lnk.TargetPath = $target
$lnk.Arguments = "app"
$lnk.WorkingDirectory = $env:USERPROFILE
$lnk.IconLocation = "$target,0"
$lnk.Save()

# 桌面快捷方式（更新器换版本时会一并改指向新版本）。
$desktop = [Environment]::GetFolderPath("Desktop")
if ($desktop) {
    $dlnk = $shell.CreateShortcut((Join-Path $desktop "Hex.lnk"))
    $dlnk.TargetPath = $target
    $dlnk.Arguments = "app"
    $dlnk.WorkingDirectory = $env:USERPROFILE
    $dlnk.IconLocation = "$target,0"
    $dlnk.Description = "Hex managed install"
    $dlnk.Save()
}

Write-Host "installed Hex NetEase $version -> $target"
Write-Host "receipt: $(Join-Path $support 'install.json')"
