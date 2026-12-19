param(
    [Parameter(Mandatory = $false)]
    [string]$AppExePath
)

$ErrorActionPreference = 'Stop'
$existing = Get-AppxPackage -Name 'QuickVideoSlicer.ShellExt' -ErrorAction SilentlyContinue
if ($existing) {
    Remove-AppxPackage -Package $existing.PackageFullName
    Write-Host '已成功移除 Win11 新版一级右键菜单扩展。'
} else {
    Write-Host '当前未注册 Win11 新版一级右键菜单扩展。'
}
