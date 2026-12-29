# Run in an ordinary PowerShell window while win-shell is running.
# Only records version numbers and changes in win-shell's own status.
param(
    [ValidateRange(1, 120)][int]$Seconds = 25,
    [string]$OutputDirectory = [Environment]::GetFolderPath('DesktopDirectory')
)

$ErrorActionPreference = 'Stop'
$app = Get-Process -Name 'win-shell' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path } | Select-Object -First 1
if (!$app) { throw 'Start win-shell first, then retry from the same Windows account.' }
$cli = Join-Path (Split-Path -Parent $app.Path) 'win-shell-cli.exe'
if (!(Test-Path -LiteralPath $cli -PathType Leaf)) {
    throw 'win-shell-cli.exe is missing next to win-shell.exe. Check the installation.'
}
$version = (Get-Item -LiteralPath $app.Path).VersionInfo.ProductVersion
$log = Join-Path $OutputDirectory ("win-shell-focus-{0:yyyyMMdd-HHmmss-fff}.txt" -f (Get-Date))
$build = [Environment]::OSVersion.Version
"win-shell=$version Windows=$build duration_s=$Seconds" |
    Out-File -LiteralPath $log -Encoding utf8 -NoClobber

Write-Host "Recording for $Seconds seconds. Leave this console open."
Write-Host 'Press Win, try typing, then press Win to close the launcher if still open. Repeat with Alt+Space.'
Write-Host 'Do not click the launcher during either test.'
$timer = [Diagnostics.Stopwatch]::StartNew()
$previous = ''
$samples = 0
do {
    try {
        $status = & $cli status 2>$null
    } catch {
        # Windows PowerShell may turn native stderr into a terminating error.
        $status = $null
    }
    if (!$status -or $LASTEXITCODE -ne 0) {
        $status = 'status unavailable'
    } elseif ($status -notmatch '^apps=\d+ explorer_hook=') {
        $status = 'unsupported status format'
    } else {
        $samples++
    }
    if ($status -ne $previous) {
        $line = '{0,6} ms  {1}' -f $timer.ElapsedMilliseconds, $status
        $line | Out-File -LiteralPath $log -Encoding utf8 -Append
        Write-Host $line
        $previous = $status
    }
    Start-Sleep -Milliseconds 100
} while ($timer.Elapsed.TotalSeconds -lt $Seconds)
"Completed. Valid samples: $samples" | Out-File -LiteralPath $log -Encoding utf8 -Append
Write-Host "Log: $log"
