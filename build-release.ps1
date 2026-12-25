# Builds BatteryHub and writes the release files (the only files users download) to release\:
#   release\BatteryHub-Taskbar-Setup-v1.0.exe        (x64)
#   release\BatteryHub-Setup-v1.0-arm64.exe          (Windows on ARM)
#   release\SHA256SUMS.txt
# With -Sign <thumbprint of a certificate in Cert:\CurrentUser\My> the add-ons, the program and the
# setups are signed, each before its checksum is taken or it is embedded.
# cargo prints progress on stderr, so failures are detected through exit codes.
param([string]$Sign)
Set-Location $PSScriptRoot

# MSVC link.exe fails (LNK1104) when the build path gets close to MAX_PATH; build elsewhere then.
if (-not $env:CARGO_TARGET_DIR -and $PSScriptRoot.Length -gt 100) {
    $env:CARGO_TARGET_DIR = Join-Path $env:TEMP 'batteryhub-target'
}

if ($Sign) {
    $cert = Get-Item "Cert:\CurrentUser\My\$Sign" -ErrorAction SilentlyContinue
    if (-not $cert) { throw "no certificate $Sign in Cert:\CurrentUser\My" }
}
function Add-Signature($file) {
    if (-not $Sign) { return }
    $done = Set-AuthenticodeSignature $file -Certificate $cert -HashAlgorithm SHA256 -TimestampServer 'http://timestamp.digicert.com'
    if ($done.Status -ne 'Valid' -or -not $done.TimeStamperCertificate) { throw "signing failed ($file): $($done.StatusMessage)" }
}

# Two setups, each with its own program embedded: x64 (BatteryHub-Taskbar-Setup-vX.exe) and ARM64
# (BatteryHub-Setup-vX-arm64.exe, built natively for ARM64). ARM64 needs:
# rustup target add aarch64-pc-windows-msvc, and the Visual Studio component
# "MSVC ... ARM64/ARM64EC build tools".
# BatteryHub up to 2.9 updates itself with the first BatteryHub-Taskbar-Setup-*.exe of a release:
# the ARM64 setup must not be called that. 2.9 also reads the version from that name when GitHub limits
# its requests, so nothing may follow the version (no "-x64").
$kind = @{ 'x86_64-pc-windows-msvc' = 'BatteryHub-Taskbar-Setup-{0}.exe'; 'aarch64-pc-windows-msvc' = 'BatteryHub-Setup-{0}-arm64.exe' }
$setups = @{}
# The official add-ons (addons\) are built first: BatteryHub is built knowing their checksums, so an
# add-on installed from a file can be checked to be the real one.
$arch = @{ 'x86_64-pc-windows-msvc' = 'x64'; 'aarch64-pc-windows-msvc' = 'aarch64' }
$addons = @{ music = 'Music'; microphone = 'Microphone'; components = 'Components' }
# The add-ons of the earlier versions: this BatteryHub still takes them, with a warning.
$now = 'v' + ((Get-Content VERSION -Raw).Trim() -replace '\.0$', '')
$env:BH_ADDON_OLDER = (Get-ChildItem addons\dist -Directory -ErrorAction SilentlyContinue | Where-Object Name -ne $now | Sort-Object { [version]$_.Name.TrimStart('v') } | ForEach-Object {
    $tag = $_.Name
    Get-Content "$($_.FullName)\SHA256SUMS.txt" | ForEach-Object { $sha, $name = $_ -split '\s+'; "$name/$sha/$tag" }
}) -join ';'
foreach ($triple in $kind.Keys) {
    foreach ($addon in $addons.Keys) {
        cargo build --release --manifest-path "addons\$addon\Cargo.toml" --target $triple --target-dir target\addons
        if ($LASTEXITCODE) { throw "add-on build failed ($addon, $triple)" }
        Add-Signature "target\addons\$triple\release\batteryhub_addon_$addon.dll"
        Set-Item "env:BH_ADDON_SHA_$($addon.ToUpper())" (Get-FileHash "target\addons\$triple\release\batteryhub_addon_$addon.dll" -Algorithm SHA256).Hash.ToLower()
    }
    cargo build --release --locked --bins --target $triple
    if ($LASTEXITCODE) { throw "cargo build failed ($triple)" }
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
    $env:BH_PAYLOAD_DIR = Join-Path $target "$triple\release"
    Add-Signature (Join-Path $env:BH_PAYLOAD_DIR 'batteryhub-taskbar.exe')
    cargo build --release --locked --manifest-path installer\Cargo.toml --target $triple
    if ($LASTEXITCODE) { throw "setup build failed ($triple)" }
    # The setup is its own cargo project, so it may build into a different target directory.
    $setupTarget = (cargo metadata --format-version 1 --no-deps --manifest-path installer\Cargo.toml | ConvertFrom-Json).target_directory
    $setups[$triple] = Join-Path $setupTarget "$triple\release\BatteryHub-Taskbar-Setup.exe"
    Add-Signature $setups[$triple]
}

$version = (Get-Content VERSION -Raw).Trim()
$label = 'v' + ($version -replace '\.0$', '')
Remove-Item release -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory release | Out-Null
foreach ($triple in $kind.Keys) {
    Copy-Item $setups[$triple] "release\$($kind[$triple] -f $label)"
}
# The add-ons are not release files: they go to addons\dist\<version>, are committed with the source,
# and BatteryHub downloads them from there, checked against that folder's signed SHA256SUMS.txt.
$dist = "addons\dist\$label"
New-Item -ItemType Directory -Force $dist | Out-Null
foreach ($triple in $kind.Keys) {
    foreach ($addon in $addons.Keys) {
        Copy-Item "target\addons\$triple\release\batteryhub_addon_$addon.dll" "$dist\BatteryHub-$($addons[$addon])-Addon-$($arch[$triple]).dll"
    }
}
Get-ChildItem "$dist\*.dll" | ForEach-Object { '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } |
    Set-Content "$dist\SHA256SUMS.txt" -Encoding ascii
Get-ChildItem release\*.exe | ForEach-Object { '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } |
    Set-Content release\SHA256SUMS.txt -Encoding ascii

# With a release-signing key (scripts\new-signing-key.ps1), SHA256SUMS.txt is signed: programs
# built with release-signing.pub refuse updates whose checksums are not signed with this key.
if (Test-Path release-signing.pub) {
    Add-Type -AssemblyName System.Core
    $key = [System.Security.Cryptography.CngKey]::Open('BatteryHub Release Signing')
    $ecdsa = New-Object System.Security.Cryptography.ECDsaCng $key
    $ecdsa.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
    foreach ($file in 'release\SHA256SUMS.txt', "$dist\SHA256SUMS.txt") {
        $sums = [IO.File]::ReadAllBytes((Resolve-Path $file))
        $sig = $ecdsa.SignData($sums)
        if (-not $ecdsa.VerifyData($sums, $sig)) { throw 'signature check failed' }
        $hex = -join ($sig | ForEach-Object { $_.ToString('x2') })
        [IO.File]::WriteAllText((Join-Path $PWD "$file.sig"), $hex + "`n")
    }
    'Signed SHA256SUMS.txt -> SHA256SUMS.txt.sig'
} else {
    'Not signed (no release-signing.pub; see scripts\new-signing-key.ps1)'
}
Get-ChildItem release | ForEach-Object { '{0,-40} {1,8:N0} KB' -f $_.Name, ($_.Length / 1KB) }
