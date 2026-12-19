$ErrorActionPreference = 'Stop'
$RootDir = Split-Path -Parent $PSScriptRoot
$OutDir = Join-Path $RootDir 'release'
$ExeSrc = Join-Path $RootDir 'src-tauri\target\release\quick-video-slicer.exe'

if (-not (Test-Path $ExeSrc)) {
    throw "未找到 $ExeSrc，请先执行 npx tauri build --no-bundle"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir 'bin') | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir 'win11-context-menu') | Out-Null

Copy-Item $ExeSrc (Join-Path $OutDir 'quick-video-slicer.exe') -Force
Copy-Item (Join-Path $RootDir 'src-tauri\bin\ffmpeg.exe') (Join-Path $OutDir 'bin\ffmpeg.exe') -Force
Copy-Item (Join-Path $RootDir 'src-tauri\bin\ffprobe.exe') (Join-Path $OutDir 'bin\ffprobe.exe') -Force
Copy-Item (Join-Path $RootDir 'src-tauri\bin\libmpv-2.dll') (Join-Path $OutDir 'bin\libmpv-2.dll') -Force

# Win11 modern shell extension assets
$ShellDll = Join-Path $RootDir 'win11-context-menu\shell_ext\target\release\qvs_shell_ext.dll'
if (Test-Path $ShellDll) {
    Copy-Item $ShellDll (Join-Path $RootDir 'win11-context-menu\qvs_shell_ext.dll') -Force
    Copy-Item $ShellDll (Join-Path $OutDir 'win11-context-menu\qvs_shell_ext.dll') -Force
}
Copy-Item (Join-Path $RootDir 'win11-context-menu\AppxManifest.xml') (Join-Path $OutDir 'win11-context-menu\AppxManifest.xml') -Force
Copy-Item (Join-Path $RootDir 'win11-context-menu\install-win11-menu.ps1') (Join-Path $OutDir 'win11-context-menu\install-win11-menu.ps1') -Force
Copy-Item (Join-Path $RootDir 'win11-context-menu\uninstall-win11-menu.ps1') (Join-Path $OutDir 'win11-context-menu\uninstall-win11-menu.ps1') -Force
Copy-Item (Join-Path $RootDir 'src-tauri\icons\128x128.png') (Join-Path $OutDir 'win11-context-menu\Logo.png') -Force

Write-Host "Portable release assembled at: $OutDir"
Get-ChildItem $OutDir -Recurse | Where-Object { -not $_.PSIsContainer } |
    Format-Table @{Name='File';Expression={$_.FullName.Substring($OutDir.Length + 1)}}, @{Name='SizeMB';Expression={[math]::Round($_.Length/1MB, 2)}}
