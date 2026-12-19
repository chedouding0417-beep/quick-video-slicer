$ErrorActionPreference = 'Stop'

$RootDir = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $RootDir 'src-tauri\bin'
$TempDir = Join-Path $RootDir '.deps-tmp'

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

$Headers = @{ 'User-Agent' = 'QuickVideoSlicer-Setup' }

function Find-7Zip {
    $cmd = Get-Command 7z -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    if (Test-Path 'C:\Program Files\7-Zip\7z.exe') { return 'C:\Program Files\7-Zip\7z.exe' }
    return $null
}

# 1. Fetch FFmpeg + FFprobe (BtbN win64 GPL static build with NVENC support)
$ffmpegTarget = Join-Path $BinDir 'ffmpeg.exe'
$ffprobeTarget = Join-Path $BinDir 'ffprobe.exe'

if (-not ((Test-Path $ffmpegTarget) -and (Test-Path $ffprobeTarget))) {
    Write-Host '[1/2] Fetching latest FFmpeg (win64 GPL + NVENC)...'
    $ffRel = Invoke-RestMethod 'https://api.github.com/repos/BtbN/FFmpeg-Builds/releases/latest' -Headers $Headers
    $ffAsset = $ffRel.assets | Where-Object { $_.name -eq 'ffmpeg-master-latest-win64-gpl.zip' } | Select-Object -First 1
    if (-not $ffAsset) { throw 'Could not find ffmpeg-master-latest-win64-gpl.zip asset.' }

    $ffZip = Join-Path $TempDir 'ffmpeg.zip'
    & curl.exe -L --fail --retry 3 -o $ffZip $ffAsset.browser_download_url
    if ($LASTEXITCODE -ne 0) { throw "Failed to download FFmpeg (exit $LASTEXITCODE)" }

    $ffExtract = Join-Path $TempDir 'ffmpeg'
    if (Test-Path $ffExtract) { Remove-Item -Recurse -Force $ffExtract }
    New-Item -ItemType Directory -Force -Path $ffExtract | Out-Null

    $sevenZip = Find-7Zip
    if ($sevenZip) {
        & $sevenZip e $ffZip -o"$ffExtract" '*/bin/ffmpeg.exe' '*/bin/ffprobe.exe' -y | Out-Null
    } else {
        Expand-Archive -Path $ffZip -DestinationPath $ffExtract -Force
    }

    $foundFfmpeg = Get-ChildItem -Path $ffExtract -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
    $foundFfprobe = Get-ChildItem -Path $ffExtract -Recurse -Filter 'ffprobe.exe' | Select-Object -First 1
    if (-not $foundFfmpeg -or -not $foundFfprobe) { throw 'ffmpeg.exe or ffprobe.exe not found in archive.' }

    Copy-Item $foundFfmpeg.FullName $ffmpegTarget -Force
    Copy-Item $foundFfprobe.FullName $ffprobeTarget -Force
    Write-Host "  -> Installed ffmpeg.exe & ffprobe.exe to $BinDir"
} else {
    Write-Host '[1/2] ffmpeg.exe & ffprobe.exe already present, skipping.'
}

# 2. Fetch libmpv-2.dll (shinchiro mpv-winbuild-cmake x86_64)
$mpvTarget = Join-Path $BinDir 'libmpv-2.dll'
if (-not (Test-Path $mpvTarget)) {
    Write-Host '[2/2] Fetching latest libmpv-2.dll (x86_64)...'
    $mpvRel = Invoke-RestMethod 'https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/latest' -Headers $Headers
    $mpvAsset = $mpvRel.assets | Where-Object { $_.name -match '^mpv-dev-x86_64-20.*\.7z$' -and $_.name -notmatch 'v3' } | Select-Object -First 1
    if (-not $mpvAsset) { throw 'Could not find mpv-dev-x86_64 archive asset.' }

    $mpvArchive = Join-Path $TempDir 'mpv-dev.7z'
    & curl.exe -L --fail --retry 3 -o $mpvArchive $mpvAsset.browser_download_url
    if ($LASTEXITCODE -ne 0) { throw "Failed to download libmpv (exit $LASTEXITCODE)" }

    $mpvExtract = Join-Path $TempDir 'mpv'
    if (Test-Path $mpvExtract) { Remove-Item -Recurse -Force $mpvExtract }
    New-Item -ItemType Directory -Force -Path $mpvExtract | Out-Null

    $sevenZip = Find-7Zip
    if ($sevenZip) {
        & $sevenZip e $mpvArchive -o"$mpvExtract" 'libmpv-2.dll' -r -y | Out-Null
    } else {
        & tar.exe -xf $mpvArchive -C $mpvExtract
    }

    $foundMpv = Get-ChildItem -Path $mpvExtract -Recurse -Filter 'libmpv-2.dll' | Select-Object -First 1
    if (-not $foundMpv) { throw 'libmpv-2.dll not found in archive.' }

    Copy-Item $foundMpv.FullName $mpvTarget -Force
    Write-Host "  -> Installed libmpv-2.dll to $BinDir"
} else {
    Write-Host '[2/2] libmpv-2.dll already present, skipping.'
}

Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
Write-Host 'All media dependencies are ready!'
Get-ChildItem $BinDir | Format-Table Name, @{Name='SizeMB';Expression={[math]::Round($_.Length/1MB, 1)}}
