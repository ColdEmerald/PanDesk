# PanDesk Android 原生 Rust 共享库（libpandesk_ffi.so）交叉编译脚本
param(
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [string[]]$Targets = @("arm64-v8a")
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
$jniOut = Join-Path $repoRoot "apps\android\android\app\src\main\jniLibs"

if (-not $env:ANDROID_NDK_HOME) {
    $sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "E:\Base\Android\Sdk" }
    $ndkRoot = Join-Path $sdk "ndk"
    if (Test-Path $ndkRoot) {
        $latest = Get-ChildItem $ndkRoot -Directory | Sort-Object Name -Descending | Select-Object -First 1
        if ($latest) {
            $env:ANDROID_NDK_HOME = $latest.FullName
        }
    }
}

if (-not $env:ANDROID_NDK_HOME -or -not (Test-Path $env:ANDROID_NDK_HOME)) {
    throw "未找到 Android NDK，请设置 ANDROID_NDK_HOME 环境变量。"
}

Write-Host "[PanDesk] 使用 NDK: $env:ANDROID_NDK_HOME"
Write-Host "[PanDesk] 输出目录: $jniOut"

$argsList = @("ndk")
foreach ($t in $Targets) {
    $argsList += @("-t", $t)
}
$argsList += @("-o", $jniOut, "build", "-p", "pandesk-ffi", "--jobs", "3")
if ($Profile -eq "release") {
    $argsList += "--release"
}

Push-Location $repoRoot
try {
    & cargo @argsList
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
} finally {
    Pop-Location
}

Write-Host "[PanDesk] Android 原生库构建完成："
Get-ChildItem -Recurse $jniOut -Filter "*.so" | ForEach-Object {
    Write-Host ("  - {0} ({1:N2} MB)" -f $_.FullName, ($_.Length / 1MB))
}
