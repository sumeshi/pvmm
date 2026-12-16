#Requires -Version 7.3
# Prepare a dedicated, versioned build tree. Do not reset an existing checkout.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$work = Join-Path $root target
$revision = '04288cfe6546dc8ebe22f7042e590a48ca8b0531'
$patch = Join-Path $root engine/openvmm.patch
$key = (Get-FileHash $patch).Hash.Substring(0, 10)
$engine = Join-Path $work "ov-$($revision.Substring(0, 8))-$key"
New-Item -ItemType Directory -Force $work | Out-Null
Push-Location $root
try {
    if (!(Test-Path "$engine/.git")) {
        git init -q $engine
        git -C $engine config core.autocrlf false
        git -C $engine config core.longpaths true
    }
    if (!(Test-Path "$engine/Cargo.toml")) {
        git -C $engine fetch --depth=1 https://github.com/microsoft/openvmm.git $revision
        git -C $engine checkout --detach $revision
    }
    if ((git -C $engine rev-parse HEAD) -ne $revision) { throw "Wrong revision in $engine" }
    if (!(Test-Path "$engine/.patched")) {
        git -C $engine apply --check $patch
        git -C $engine apply $patch
        New-Item -ItemType File "$engine/.patched" | Out-Null
    }
    git -C $engine apply --reverse --check $patch
    New-Item -ItemType Directory -Force "$engine/clausvm" | Out-Null
    Copy-Item Cargo.toml "$engine/clausvm/"
    Copy-Item -Recurse -Force src "$engine/clausvm/"
    Copy-Item engine/player.rs "$engine/openvmm/openvmm_entry/src/"
    Copy-Item engine/snapshot.rs "$engine/vm/devices/storage/disklayer_ram/src/"

    $engine
} finally {
    Pop-Location
}
