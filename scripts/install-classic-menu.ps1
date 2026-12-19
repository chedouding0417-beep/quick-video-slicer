param(
    [Parameter(Mandatory = $false)]
    [string]$AppExePath
)

$ErrorActionPreference = 'Stop'
$RootDir = Split-Path -Parent $PSScriptRoot

if (-not $AppExePath) {
    $candidates = @(
        (Join-Path $RootDir 'src-tauri\target\release\quick-video-slicer.exe'),
        (Join-Path $RootDir 'src-tauri\target\debug\quick-video-slicer.exe')
    )
    $AppExePath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if (-not $AppExePath -or -not (Test-Path $AppExePath)) {
    throw '未找到 quick-video-slicer.exe，请先运行 npm run tauri build'
}

$exts = @('.mp4', '.mkv', '.mov', '.avi', '.webm', '.flv', '.ts', '.m4v', '.wmv')
foreach ($ext in $exts) {
    $keyPath = "HKCU:\Software\Classes\SystemFileAssociations\$ext\shell\QuickVideoSlicer"
    New-Item -Path "$keyPath\command" -Force | Out-Null
    Set-ItemProperty -Path $keyPath -Name '(Default)' -Value '快速裁切视频'
    Set-ItemProperty -Path $keyPath -Name 'Icon' -Value "`"$AppExePath`",0"
    Set-ItemProperty -Path "$keyPath\command" -Name '(Default)' -Value "`"$AppExePath`" `"%1`""
}

Write-Host "经典右键菜单已安装！绑定程序：$AppExePath"
