param([string]$KeyPath = "$HOME/.tauri/win-shell.key")
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
if (!(Test-Path -LiteralPath $KeyPath)) { throw "Missing signing key: $KeyPath" }
$config = Get-Content src-tauri/tauri.conf.json -Raw -Encoding utf8 | ConvertFrom-Json
$version = $config.version
if ((Get-Content "$KeyPath.pub" -Raw).Trim() -ne $config.plugins.updater.pubkey) {
    throw 'Signing key does not match the application public key.'
}
if (!(Select-String -Quiet -Path Cargo.toml -SimpleMatch ('version = "' + $version + '"'))) {
    throw 'Versions in Cargo.toml and tauri.conf.json must match.'
}
cargo build --release --locked -p win-shell -p win-shell-cli
if ($LASTEXITCODE) { throw 'Build failed' }
$env:TAURI_SIGNING_PRIVATE_KEY = (Resolve-Path $KeyPath).Path
try {
    cargo tauri bundle --ci --bundles nsis --config src-tauri/release.conf.json
    if ($LASTEXITCODE) { throw 'Bundle failed' }
} finally {
    Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
}
$file = "win-shell_${version}_x64-setup.exe"
$bundle = "target/release/bundle/nsis"
$notes = ((Get-Content CHANGELOG.md -Raw -Encoding utf8) -split '(?m)^## ')[1]
if (!$notes.StartsWith($version)) { throw 'Missing changelog for this version' }
$manifest = [ordered]@{
    version = $version
    notes = ($notes -split '\n', 2)[1].Trim()
    pub_date = [DateTime]::UtcNow.ToString("yyyy-MM-dd'T'HH:mm:ss'Z'")
    platforms = @{
        'windows-x86_64' = @{
            url = "https://github.com/zlaer/win-shell/releases/download/v$version/$file"
            signature = (Get-Content "$bundle/$file.sig" -Raw).Trim()
        }
    }
}
$utf8 = [System.Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText("$PWD/$bundle/latest.json", ($manifest | ConvertTo-Json -Depth 5), $utf8)
$hash = (Get-FileHash "$bundle/$file" -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$PWD/$bundle/SHA256SUMS.txt", "$hash  $file`n", $utf8)
cargo test --locked -p win-shell --test release -- --ignored
if ($LASTEXITCODE) { throw 'Signature verification failed' }
Write-Host "Release files: $bundle"
