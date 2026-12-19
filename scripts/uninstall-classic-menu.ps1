$ErrorActionPreference = 'Stop'
$exts = @('.mp4', '.mkv', '.mov', '.avi', '.webm', '.flv', '.ts', '.m4v', '.wmv')
foreach ($ext in $exts) {
    $keyPath = "HKCU:\Software\Classes\SystemFileAssociations\$ext\shell\QuickVideoSlicer"
    if (Test-Path $keyPath) {
        Remove-Item -Path $keyPath -Recurse -Force
    }
}
Write-Host '经典右键菜单已卸载。'
