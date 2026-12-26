# PanDesk Windows 低优先级静音编译启动脚本
# 说明：刻意不使用 param() 块，避免 PowerShell 将透传给 cargo 的 `--`、`-D`、`-p` 等参数误解析为脚本选项。
# 用法示例：
#   pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/quiet-cargo.ps1 fmt --all -- --check
#   pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/quiet-cargo.ps1 clippy --workspace --all-targets --all-features -- -D warnings
#   pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/quiet-cargo.ps1 -Priority Idle -Jobs 2 build -p pandesk-desktop

$Priority = 'BelowNormal'
$Jobs = 0
$CargoArgs = New-Object System.Collections.Generic.List[string]
$validPriorities = @('Idle', 'BelowNormal', 'Normal')

$i = 0
while ($i -lt $args.Count) {
    $token = [string]$args[$i]
    if ($CargoArgs.Count -eq 0 -and ($token -eq '-Priority' -or $token -eq '--priority')) {
        if ($i + 1 -ge $args.Count) {
            Write-Error '缺少 -Priority 参数值，可选：Idle、BelowNormal、Normal'
            exit 1
        }
        $Priority = [string]$args[$i + 1]
        if ($validPriorities -notcontains $Priority) {
            Write-Error "无效的 -Priority 值：$Priority（可选：Idle、BelowNormal、Normal）"
            exit 1
        }
        $i += 2
        continue
    }
    if ($CargoArgs.Count -eq 0 -and ($token -eq '-Jobs' -or $token -eq '--jobs')) {
        if ($i + 1 -ge $args.Count) {
            Write-Error '缺少 -Jobs 参数值（正整数）'
            exit 1
        }
        $parsedJobs = 0
        if (-not [int]::TryParse([string]$args[$i + 1], [ref]$parsedJobs) -or $parsedJobs -lt 1) {
            Write-Error "无效的 -Jobs 值：$($args[$i + 1])（需为正整数）"
            exit 1
        }
        $Jobs = $parsedJobs
        $i += 2
        continue
    }
    $CargoArgs.Add($token)
    $i += 1
}

if ($CargoArgs.Count -eq 0) {
    Write-Error '请传入要执行的 cargo 参数，例如：scripts/quiet-cargo.ps1 check --workspace'
    exit 1
}

# 同步 Windows 用户环境变量中的 Cargo / Rustup 路径（兼容未重启宿主终端的场景）
$userCargoHome = [Environment]::GetEnvironmentVariable('CARGO_HOME', 'User')
if ($userCargoHome -and (-not $env:CARGO_HOME -or -not (Test-Path $env:CARGO_HOME))) {
    $env:CARGO_HOME = $userCargoHome
}
$userRustupHome = [Environment]::GetEnvironmentVariable('RUSTUP_HOME', 'User')
if ($userRustupHome -and (-not $env:RUSTUP_HOME -or -not (Test-Path $env:RUSTUP_HOME))) {
    $env:RUSTUP_HOME = $userRustupHome
}
if ($env:CARGO_HOME) {
    $cargoBin = Join-Path $env:CARGO_HOME 'bin'
    if ((Test-Path $cargoBin) -and -not ($env:Path -split ';' | Where-Object { $_ -ieq $cargoBin })) {
        $env:Path = "$cargoBin;$env:Path"
    }
}

$process = [System.Diagnostics.Process]::GetCurrentProcess()
$process.PriorityClass = [System.Diagnostics.ProcessPriorityClass]::$Priority

$previousJobs = $env:CARGO_BUILD_JOBS
$repoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $repoRoot
try {
    if ($Jobs -gt 0) {
        $env:CARGO_BUILD_JOBS = [string]$Jobs
    }
    $argArray = $CargoArgs.ToArray()
    & cargo @argArray
    $exitCode = $LASTEXITCODE
} finally {
    if ($Jobs -gt 0) {
        if ($null -eq $previousJobs) {
            Remove-Item Env:CARGO_BUILD_JOBS -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_BUILD_JOBS = $previousJobs
        }
    }
    Pop-Location
}

exit $exitCode
