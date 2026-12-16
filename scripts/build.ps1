#Requires -Version 7.3
[CmdletBinding()]
param([switch]$Release)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$IsWindows -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'Build on Windows 11 x64 with the MSVC toolchain.'
}

$root = Split-Path $PSScriptRoot
$work = Join-Path $root target
$target = 'x86_64-pc-windows-msvc'
$buildProfile = if ($Release) { 'release' } else { 'debug' }

function Get-VerifiedFile([string]$Url, [string]$File, [string]$Sha256) {
    if (!(Test-Path -LiteralPath $File) -or (Get-FileHash -LiteralPath $File).Hash -ne $Sha256) {
        Invoke-WebRequest -Uri $Url -OutFile $File
    }
    if ((Get-FileHash -LiteralPath $File).Hash -ne $Sha256) { throw "Invalid checksum for $File" }
}

New-Item -ItemType Directory -Force $work | Out-Null
Push-Location $root
$oldProtoc = $env:PROTOC
$oldStack = $env:RUST_MIN_STACK
$oldTarget = $env:CARGO_TARGET_DIR
$oldGenerator = $env:CMAKE_GENERATOR
try {
    $env:RUST_MIN_STACK = '8388608'
    cargo test --locked --target $target
    $engine = & "$PSScriptRoot/prepare.ps1"
    Get-VerifiedFile 'https://github.com/protocolbuffers/protobuf/releases/download/v27.1/protoc-27.1-win64.zip' "$work/protoc.zip" 'da531c51ccd1290d8d34821f0ce4e219c7fbaa6f9825f5a3fb092a9d03fe6206'
    Expand-Archive "$work/protoc.zip" "$work/protoc" -Force
    $env:PROTOC = "$work/protoc/bin/protoc.exe"
    $env:CARGO_TARGET_DIR = "$work/engine"
    Set-Location $engine
    cargo test --locked --target $target -p disklayer_ram --lib snapshot::tests
    cargo test --locked --target $target -p uidevices --lib keyboard::tests
    cargo test --locked --target $target -p firmware_uefi --features crypto/native,pvmm-console --lib pvmm_console
    cargo test --locked --target $target -p openvmm_entry --features crypto/native --lib player::tests
    $flags = @('--locked', '--target', $target, '-p', 'openvmm', '--no-default-features', '--features', 'virt_whp,net_consomme,tpm')
    # Check the dependency set actually selected by the release feature flags.
    $notices = Get-Content -Raw "$root/licenses/ThirdParty.txt"
    $packages = cargo tree @flags --edges normal --prefix none --format '{p}'
    foreach ($package in ($packages | Sort-Object -Unique)) {
        if ($package -match '^([^ ]+) v([^ ]+)(?: \(proc-macro\))?(?: \(\*\))?$' -or
            $package -match '^([^ ]+) v([^ ]+) \(https://') {
            if (!$notices.Contains("$($Matches[1]) $($Matches[2]) (")) {
                throw "Missing license entry for $package"
            }
        }
    }
    if ($Release) { $flags += '--release' }
    # The TPM build uses cmake-rs, whose VS version detection lags MSVC updates.
    # Use the x64 Developer Shell tools without probing for a VS generator.
    $env:CMAKE_GENERATOR = 'NMake Makefiles'
    cargo build @flags

    Get-VerifiedFile 'https://github.com/microsoft/mu_msvm/releases/download/v26.0.62/firmware-RELEASE-X64-CLANGPDB.tar.gz' "$work/uefi.tar.gz" '949459bcebf95d2c65c92feb172e082446726205e73645c680de08f956a86326'
    tar -xzf "$work/uefi.tar.gz" -C $work FV/MSVM.fd
    if ((Get-FileHash "$work/FV/MSVM.fd").Hash -ne 'b4e0631b6d8275756b934343510689c9a46d77a2d728f0bc2ddbee61a805fc0a') {
        throw 'Unexpected firmware'
    }
    $out = "$work/portable-$buildProfile"
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item "$work/engine/$target/$buildProfile/openvmm.exe" "$out/pvmm.exe"
    $info = (Get-Item "$out/pvmm.exe").VersionInfo
    if ($info.ProductName -cne 'PVMM' -or $info.OriginalFilename -cne 'pvmm.exe' -or $info.CompanyName -cne 'sumeshi') {
        throw 'Wrong PVMM executable metadata'
    }
    if ($env:GITHUB_REF_TYPE -eq 'tag' -and "v$($info.ProductVersion)" -cne $env:GITHUB_REF_NAME) {
        throw 'Product version does not match the release tag'
    }
    Copy-Item "$work/FV/MSVM.fd", "$root/LICENSE", "$root/README.md" $out
    Copy-Item -Recurse -Force "$root/licenses" $out
    & "$out/pvmm.exe" --help
    Compress-Archive -Force -Path "$out/pvmm.exe", "$out/MSVM.fd", "$out/LICENSE", "$out/README.md", "$out/licenses" -DestinationPath "$work/pvmm-$buildProfile.zip"
    Write-Host "Built $out/pvmm.exe"
} finally {
    $env:PROTOC = $oldProtoc
    $env:RUST_MIN_STACK = $oldStack
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CMAKE_GENERATOR = $oldGenerator
    Pop-Location
}
