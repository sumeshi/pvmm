# Testing PVMM

## Results so far

| Area | Evidence |
| --- | --- |
| CLI, arguments, input conversion and history | 12 tests passed on Linux, including session argument round trips and concurrent history updates |
| OpenVMM integration | 7 tests passed on Linux covering Windows 11 mode, boot key options, deferred save after disk teardown, overwrite refusal and retry, branch restoration across processes, configuration, ISO devices, NIC selection and VHDX writes and reopening |
| Upstream disk_layered and disklayer_ram | 6 and 19 tests passed on Linux respectively. The delta and export tests cover legacy ISO geometry, bounded sparse batches, 512 and 4096 byte sectors, corruption, wrong bases and overwrite refusal |
| Windows x64 | Rust type checks passed for the frontend, openvmm_entry, openvmm_resources, openvmm_hypervisors and their tests |
| Windows package | [Windows x64 CI](https://github.com/sumeshi/pvmm/actions/runs/49783918933) passed the build, extracted ZIP, metadata, launcher and diagnostic checks. |
| GUI Start | [Previous package](https://github.com/sumeshi/pvmm/actions/runs/49778584918) reproduced OS error 50. [Fixed package](https://github.com/sumeshi/pvmm/actions/runs/49788328119) reached the expected missing firmware check on Windows Server 2025. |
| Windows 11 Home and Pro hardware | Pending. CI uses Windows Server 2025 |
| Alpine and WinPE boot, display, input, guest I/O, connectivity and forced termination | Pending on both editions |

The VHDX test creates a temporary 64 MiB dynamic image, writes sector 8 and reads it back. It closes all handles, reopens with a fresh delta and verifies the original value. The full base file must match the original after each run. Linux uses the Rust VHDX parser. Windows runs the same test through VHDMP in `build.ps1`. Configuration tests use dummy ISO and firmware files and do not boot a guest.

## Developer checks

Run from the repository root with stable Rust, Git and PowerShell 7.3 or later. Linux testing also needs protoc 27.1, OpenSSL development files, pkg-config and a C compiler. Linux is a test host only.

```powershell
cargo fmt --check
rustfmt --edition 2024 --check engine/player.rs engine/snapshot.rs
cargo test --locked
rustup target add x86_64-pc-windows-msvc
cargo clippy --locked --target x86_64-pc-windows-msvc --all-targets -- -D warnings
$engine = & ./scripts/prepare.ps1
Push-Location $engine
$env:PROTOC = (Get-Command protoc).Source
$env:RUST_MIN_STACK = '8388608'
cargo test --locked -p openvmm_entry --lib --features crypto/native player::tests
cargo test --locked -p disklayer_ram -p disk_layered --lib
cargo test --locked -p uidevices --lib keyboard::tests
Pop-Location
```

For a Windows Rust type check on Linux, keep the environment variables above and run the commands below. Selecting external SQLite skips a C build that requires the MSVC librarian. This check does not produce or run a Windows executable. Leave this variable unset for native Windows builds.

```powershell
Push-Location $engine
$env:LIBSQLITE3_SYS_USE_PKG_CONFIG = '1'
cargo check --locked --target x86_64-pc-windows-msvc --tests -p openvmm_entry -p openvmm_hypervisors -p openvmm_resources --features crypto/native,openvmm_hypervisors/virt_whp,openvmm_resources/virt_whp,openvmm_resources/net_consomme
Remove-Item Env:LIBSQLITE3_SYS_USE_PKG_CONFIG
Pop-Location
```

## Windows hardware acceptance tests

Repeat on physical Windows 11 Home and Pro x64 hosts. Record OS build, CPU, HypervisorPlatform status, privileges, image versions and SHA-256 hashes, commands, exit codes and logs. Run `Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform` in elevated PowerShell. Record unavailable features as unsupported. Retest after any required firmware changes or restart.

1. Download an official UEFI-bootable Alpine Linux x86_64 ISO and verify the publisher's hash. On a development PC with the Microsoft Windows ADK and Windows PE add-on, open **Deployment and Imaging Tools Environment** and run these commands. Keep the generated WinPE image local.

   ```cmd
   copype amd64 C:\WinPE_amd64
   MakeWinPEMedia /ISO C:\WinPE_amd64 C:\images\winpe.iso
   ```

2. Build using the [README](../README.md). Test both ISOs and a copy of a bootable UEFI test VHDX. Cover normal and forced termination for each image.

   ```powershell
   pwsh -File .\scripts\verify.ps1 -Image C:\images\alpine.iso
   pwsh -File .\scripts\verify.ps1 -Image C:\images\winpe.iso
   pwsh -File .\scripts\verify.ps1 -Image C:\images\base.vhdx
   pwsh -File .\scripts\verify.ps1 -Image C:\images\base.vhdx -ForceStop
   ```

3. Boot to a shell. Press a key during “Press any key” if prompted. Test typing, arrows, modifiers, window switching, clicks, dragging and scrolling. Use a graphical application such as Notepad in WinPE to verify mouse input. A text-only Alpine session cannot confirm it. Check the guest CPU count and available memory with `--cpus 4 --memory 8192`.
4. Identify the disk using `lsblk` or `/proc/partitions` in Alpine, or `list disk` and `list volume` in WinPE's `diskpart`. For ISO boots, initialize, format and mount only the blank 64 GiB guest disk. For VHDX boots, use an existing writable test volume. Avoid the host, WinPE's X: drive and Alpine's RAM root. Write a marker, read it back and flush writes. Verify that it survives a guest reboot.
5. Shut down with `poweroff` in Alpine or `wpeutil shutdown` in WinPE. For forced termination press Enter when prompted by the script. On the second launch, verify the marker is gone and the ISO scratch disk is uninitialized. Close the window, check that the process exited and confirm the base opens exclusively. The script checks only exit codes and SHA-256. Repeat forced termination during active writes.
6. With networking off, inspect `ip link` and `ip route` in Alpine or `ipconfig /all` in WinPE. Verify there is no external adapter or route and that a controlled external HTTP server is unreachable. Repeat with `-Network` and confirm DHCP and access to the same server. If both fail, the isolation result is inconclusive.
7. Inspect DLLs with `dumpbin /dependents target\portable-release\pvmm.exe`. Extract the ZIP and repeat on a clean PC without developer tools, QEMU, Docker, VirtualBox or Hyper-V management services.

## WHP initialization failures

The sequence `failed to create the prototype partition`, `failed to set extended vm exits`, `-2147024809` means Windows rejected a WHP setting with E_INVALIDARG (0x80070057) before any guest instructions ran. The error alone cannot identify the rejected bit.

This occurred on build `1ae9ba7` with an Alpine ISO. Since `93cab2e`, PVMM checks supported exits and skips the GPA fault optimization when unsupported. If WHP advertises support but returns the same error, PVMM retries once without that optimization. Missing notifications for SynIC or vPCI offload select OpenVMM's software implementation. Keep mandatory notifications enabled.

Retry with the same image. Record `WHP exits: requested=... supported=...`, any retry message and whether the boot screen appears. On failure, include the Windows version and OS build from `winver`, whether the host is physical or virtual, and the log through the final error. The CI `--help` check never creates a WHP partition.

## WHP function loading and diagnostics

On Windows 10 Home 22H2 (19045.7943), build `93cab2e` stopped with `could not load: 127` after `requested=0x27 supported=0x3ff`. Windows error 127 means ERROR_PROC_NOT_FOUND. The old `api.rs:113` refers to a macro shared by multiple functions, so the location alone cannot identify the missing export.

On builds since `17da4d3`, retry with `--debug`.

- Check `pvmm build=` and `Windows OsVersion` to identify the build and host. OpenVMM's version string can stay the same across patch changes.
- `WHv...=false` indicates a missing function. Some functions may be unused. Check the final error as well.
- If either clock Suspend or Resume is missing, the clock starts on first vCPU execution without explicit freezing. Missing notification ports select software event delivery.
- Upstream vCPU configuration requires `WHvGetVirtualProcessorCpuidOutput`. If missing, startup stops and reports the function name. Host CPU information cannot substitute for it.
- Inspect lines surrounding `fatal error` or `panic on`. Optimized builds may show only addresses in some frames. Killing the process bypasses the panic hook.

In an empty writable folder, run `pvmm.exe --debug missing.iso`. Expect a missing-file error, exit code 1 and one log. Retry with a real ISO to exercise partition creation and guest boot.

## Launcher and disk snapshots on hardware (pending)

On Windows 11 with Rust MSVC, run `cargo run --locked --example launcher` to preview sample data without building OpenVMM. The preview starts no guest and writes no history. Try selecting branches, dragging the graph and zooming with the wheel.

1. Double-click the packaged EXE. Open two images and assign different colors using the circles. Turn networking on, switch images and verify it resets to off. Relaunch and check that colors, CPU and memory persist while networking stays off. At 100% and 150% scaling, check for clipped text, Tab navigation, ISO drop, CPU and memory adjustment, default networking and cancellation. The Actions window smoke test only opens and closes the launcher.
2. Record the Alpine ISO SHA-256 and start without a snapshot. In the guest check `cat /proc/partitions` and `mount`. Write and sync a marker on the extra test disk only. Reboot the guest and verify the session continues without a prompt. Run `poweroff` and verify that the console closes and a single disk choice appears.
3. Click **Save snapshot**. Cancel the file picker and verify the choice remains. Retry with an existing name and verify no overwrite. Save as `A.pvmm`. Check that A appears without reopening PVMM, select A and click **Start** and check that the guest cold boots and can read the marker. No running applications or RAM filesystem contents should resume.
4. Change the marker and close the guest window. Check for the abrupt-stop warning. Choose **Discard**. Verify that A's hash is unchanged and restoring A reads the original marker.
5. Start from A again. Change the marker, flush writes and shut down. Save as B. Verify the graph shows B under A and both restore independently. Verify a fresh base shows neither value. Check rejection of a mismatched ISO and a corrupt copy of A.
6. Repeat with a standalone VHDX. Test **Save snapshot** after Alt+F4 and **Discard** after guest shutdown. For the abrupt stop, record filesystem consistency separately. Test save failure with a destination that cannot accept the entire file, then retry to a writable destination. Verify that only successful saves appear in history.
7. Compare the base SHA-256 after each test. Kill the PVMM process during a guest write and during a save. Check for incomplete temporary files. Verify CLI sessions never prompt and that a window close skips CLI `--save`.

### Release regression checks

To reproduce the child process check without booting a guest, copy only `pvmm.exe` to a new writable directory with spaces in its name. Open the launcher, select an ISO and click **Start**. The guest process should report the missing `MSVM.fd`. Use the full extracted package for the remaining tests.

1. Open the extracted EXE in Explorer and from PowerShell, including from a folder with spaces. Start two VMs. If startup fails, record the executable path and both Windows launch errors if shown. Test the same ISO using `pvmm.exe --debug image.iso` to distinguish process launch from WHP initialization.
2. Start with automatic discard enabled, change the global setting and verify that the running guest still shows auto-discard. Choose **Ask on exit for this session**, check that the indicator clears and shut down to save. Repeat in the opposite direction. A running guest must never silently adopt a new discard setting.
3. Verify the properties of pvmm.exe, open both packaged README links and check licenses/ThirdParty.txt. Verify that a prerelease tag yields the matching product version.
4. With Windows 11 mode enabled, use official installation media to check Windows Setup, the 64 GiB target, Secure Boot and TPM 2.0. Keep device encryption disabled or record recovery keys externally. Check a cold boot from a saved disk. Restore and export an older 32 GiB ISO snapshot and confirm its geometry is unchanged.

### Launcher and concurrent sessions

1. In a fresh portable folder check the centered empty state. Use **+** to add an ISO. Hover the filename and click it to open the picker. Cancel and verify its text size stays fixed. Rename the VM and verify that only its display name changes.
2. Start the ISO and a different VHDX together. Check the active indicators and independent guest titles. Verify that another start of the same entry is unavailable. Close the launcher, verify it minimizes and restore it.
3. Shut down both guests and save to different paths while editing a VM name. On a large disk, verify that elapsed time keeps increasing, byte counts and percentages track each phase separately, and the bar animates during finalization. Verify that each new node appears under the correct VM, then restart the launcher and restore both. Measure elapsed time on the same storage and disk workload before comparing versions.

## Windows DVD boot key

An earlier CLI build with `Windows11_Client_x64_en-us_26300_9457.iso` left “Press any key” visible. The keyboard protocol connected at about 0.8 seconds, UEFI boot failed around 4.5 seconds and the app stopped around 30 seconds. A visible prompt may already have expired. In mu_msvm v26.0.62, `DeviceBootManagerLib.c` returns the result of `EfiBootManagerBoot` for `FilterOnlyMedia` targets. An HDD log label alone cannot rule out a DVD attempt.

1. Launch the same ISO with only `--debug`. Press Space during the prompt. Check the focused field of `console ready`, then compare the order of `synthetic keyboard input active`, `console received first key press`, `first key press written to VMBus` and the UEFI result.
2. Close the window and retry with `--debug --boot-key-ms 1500` without manual input. Expect `sending one ISO boot key` in place of the host key event. Increase the delay if the keyboard was inactive and decrease it if boot had already failed.
3. A completed VMBus write does not prove firmware acceptance. Verify Windows Setup appears and separately test manual input. Four Linux uidevices tests exercised the virtual channel, including Space make and break events. Hardware verification is pending.

### Checking ConIn with a Windows ISO

On build `696dcb8`, Windows 11 Client x64 26300.9457 timed out after successful key transmission at both 500 and 2000 ms delays. With 2000 ms, keyboard activation occurred at 0.827 seconds, the VMBus write at 2.359 seconds and boot failure at 4.459 seconds. UEFI diagnostics arrive in batches. Log timestamps alone cannot establish the order of guest events.

Use the executable and MSVM.fd from the same build with the same ISO.

```powershell
.\pvmm.exe --debug --boot-key-ms 2000 ..\Windows11_Client_x64_en-us_26300_9457.iso
```

- Look for `seeding guest UEFI ConIn with VMBus keyboard`. Initial enumeration can still produce `Handles with gEfiVmbusProtocolGuid not found`.
- For `guest UEFI ConIn write request`, check the keyboard flag. False means the request lacks a known keyboard path. Verify write success and input reception separately.
- Once Windows Setup appears, verify that Tab moves focus and exit without installing. Repeat with manual input and no automatic key. Confirm Alpine login still works.

All 48 Linux tests passed with `cargo test --locked -p firmware_uefi --features crypto/native,pvmm-console --lib`. Hardware boot and input acceptance tests remain pending.

## Portable workflows and disk output

Linux integration tests export an ISO working-disk marker, reopen and clone the generated VHDX, apply another snapshot to that VHDX and check both the original and merged sectors. The tests also reject an existing target and a mismatched base. The configuration test checks that an ISO has a DVD request channel. These tests do not establish bootability or live ejection.

A Windows Server 2025 preview run [edited a snapshot name and description and selected a default](https://github.com/sumeshi/pvmm/actions/runs/49723995714). A [synthetic console test](https://github.com/sumeshi/pvmm/actions/runs/49724395318) verified the title bar commands, key sequence, eject callback and discard override. Neither preview ran a guest.

On Windows 11 hardware, use disposable copies of test images and record hashes before and after each operation.

1. Open one image inside the portable folder and another outside. Save two branches. Edit a name and description, set a default, select a different node for one launch, then switch away and back. Check the original default and marker. Move the entire portable folder and repeat from a different working directory.
2. Remove a snapshot from history and check the file remains. Reopen it, cancel deletion, then confirm deletion on a test copy. Check that a child still restores, and that deleting a default selects the base next time.
3. Export an installed disk to a new VHDX. Boot it independently without the original ISO. Clone a selected snapshot to another folder. Verify the new sidebar entry, CPU and RAM, initial network state, marker and independent history. Test low space and existing output names.
4. Use the guest title bar menu to send Ctrl+Alt+Del to a Windows guest. Check for a response in the guest and no stuck modifiers. Eject an unused ISO, verify the drive becomes empty and verify a new session attaches the ISO again.
5. Enable **Always discard on exit**. Verify guest shutdown and window close both skip the prompt. Use **Ask on exit for this session**, shut down cleanly and save once. The next session should still discard automatically. Re-enable prompting in Settings.
