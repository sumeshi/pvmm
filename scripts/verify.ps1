#Requires -Version 7.3
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Image,
    [string]$Exe = "$PSScriptRoot/../target/portable-debug/clausvm.exe",
    [switch]$ForceStop,
    [switch]$Network
)
$ErrorActionPreference = 'Stop'
$base = (Get-Item -LiteralPath $Image).FullName
$binary = (Get-Item -LiteralPath $Exe).FullName
$before = (Get-FileHash -LiteralPath $base -Algorithm SHA256).Hash
Write-Host "Base SHA-256 $before"
foreach ($run in 1,2) {
    $info = [Diagnostics.ProcessStartInfo]::new($binary)
    $info.UseShellExecute = $false
    $info.ArgumentList.Add($base)
    if ($Network) { $info.ArgumentList.Add('--network') }
    $vm = [Diagnostics.Process]::Start($info)
    try {
        Write-Host "Session $run (PID $($vm.Id))"
        if ($run -eq 1 -and $ForceStop) {
            $null = Read-Host 'Write the marker in the guest, sync, then press Enter here to kill this VM'
            if ($vm.HasExited) { throw 'VM exited before the forced-stop check.' }
            $vm.Kill()
        } elseif ($run -eq 1) {
            Write-Host 'Write the marker in the guest, sync, then shut down the guest.'
        } else {
            Write-Host 'Check that the marker is absent and close the VM window.'
        }
        $vm.WaitForExit()
        if (!($run -eq 1 -and $ForceStop) -and $vm.ExitCode -ne 0) {
            throw "VM exited with status $($vm.ExitCode)"
        }
    } finally {
        $vm.Dispose()
        $after = (Get-FileHash -LiteralPath $base -Algorithm SHA256).Hash
        if ($before -ne $after) { throw "Base image changed to $after" }
        Write-Host "Session $run SHA-256 unchanged"
    }
}
Write-Host 'Only exit status and file hashes were checked automatically. Record guest observations separately.'
