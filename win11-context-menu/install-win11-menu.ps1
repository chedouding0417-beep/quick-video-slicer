param(
    [Parameter(Mandatory = $false)]
    [string]$AppExePath
)

$ErrorActionPreference = 'Stop'
$MenuDir = $PSScriptRoot
$RootDir = Split-Path -Parent $MenuDir

if (-not $AppExePath) {
    $candidates = @(
        (Join-Path $RootDir 'src-tauri\target\release\quick-video-slicer.exe'),
        (Join-Path $RootDir 'src-tauri\target\debug\quick-video-slicer.exe')
    )
    $AppExePath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if (-not $AppExePath -or -not (Test-Path $AppExePath)) {
    throw "未找到 quick-video-slicer.exe，请先完成项目编译。"
}

# Persist exe path for COM extension
$CfgDir = Join-Path $env:APPDATA 'QuickVideoSlicer'
New-Item -ItemType Directory -Force -Path $CfgDir | Out-Null
Set-Content -Path (Join-Path $CfgDir 'exe_path.txt') -Value $AppExePath -Encoding UTF8

# Ensure COM DLL is compiled
$DllPath = Join-Path $MenuDir 'qvs_shell_ext.dll'
if (-not (Test-Path $DllPath)) {
    $BuiltDll = Join-Path $MenuDir 'shell_ext\target\release\qvs_shell_ext.dll'
    if (-not (Test-Path $BuiltDll)) {
        Write-Host 'Compiling Win11 Shell Extension COM DLL...'
        Push-Location (Join-Path $MenuDir 'shell_ext')
        try {
            & cargo build --release
            if ($LASTEXITCODE -ne 0) { throw '编译 Win11 Shell Extension DLL 失败' }
        } finally {
            Pop-Location
        }
    }
    Copy-Item $BuiltDll $DllPath -Force
}

# Copy Logo.png for sparse manifest
$LogoSrc = Join-Path $RootDir 'src-tauri\icons\128x128.png'
$LogoDst = Join-Path $MenuDir 'Logo.png'
if ((Test-Path $LogoSrc) -and -not (Test-Path $LogoDst)) {
    Copy-Item $LogoSrc $LogoDst -Force
}

# Remove existing sparse package if present
$existing = Get-AppxPackage -Name 'QuickVideoSlicer.ShellExt' -ErrorAction SilentlyContinue
if ($existing) {
    Remove-AppxPackage -Package $existing.PackageFullName
}

# Register sparse package using ExternalLocation pointing to exe directory
$ExternalDir = Split-Path -Parent $AppExePath
Copy-Item $DllPath (Join-Path $ExternalDir 'qvs_shell_ext.dll') -Force

Add-AppxPackage -Register (Join-Path $MenuDir 'AppxManifest.xml') -ExternalLocation $ExternalDir
Write-Host 'Win11 新版一级右键菜单扩展注册成功！'
