# PVMM

**PVMM is a lightweight, portable frontend for [Microsoft OpenVMM](https://github.com/microsoft/openvmm), designed for disposable virtual machines on Windows.**

<img width="900" alt="image" src="https://github.com/user-attachments/assets/686ff13c-1550-429a-ae6a-5455adf8cc41" />

PVMM targets Windows 11 x64 and embeds OpenVMM in `pvmm.exe`. No separate OpenVMM installation is required.

Thank you to the OpenVMM maintainers and contributors for sharing the virtualization engine, device implementations and documentation that make PVMM possible.

## Run a VM

1. Enable CPU virtualization in firmware and **Windows Hypervisor Platform** in Windows Features. Restart Windows.
2. Download the Windows x64 ZIP from [Releases](https://github.com/sumeshi/pvmm/releases) or **pvmm-windows-x64** from a successful [Windows build](https://github.com/sumeshi/pvmm/actions/workflows/windows.yml). Extract the entire ZIP to a writable folder. Keep `MSVM.fd` beside `pvmm.exe`.
3. Run `pvmm.exe`. Click **+** or drop your own ISO or standalone VHDX onto the launcher. Choose CPU and memory, then click **Start**. Networking defaults to off.
4. Shut down inside the guest. Choose **Discard** or **Save snapshot**. Closing the guest window stops it abruptly and can lose recent writes.

Use trusted images only. Guests need x64 UEFI and Hyper-V synthetic devices. Isolation against malicious guests and full Windows 11 Home and Pro compatibility remain unverified.

The launcher stays open. You can start different VMs together, one session per entry. Each guest uses host RAM for both memory and disk changes. Click the colored circle to change its color or choose **… → Rename VM** beside Start to change its display name.

### Windows 11 guests (experimental)

**Settings → Enable Windows 11 mode** or `--windows11` enables Windows Secure Boot and a virtual TPM 2.0. Use at least 2 vCPUs and 4 GiB of RAM. Windows Setup and hardware compatibility still need testing.

**TPM keys are lost on exit.** Disable guest device encryption before saving a snapshot or keep a BitLocker recovery key outside the VM. A disk snapshot cannot restore TPM secrets.

## Reuse a setup

Install your tools on the guest disk. Shut down, choose **Save snapshot** and pick a new `.pvmm` file. The first save checks the entire original image, which can take time. Snapshots are unencrypted.

- **ISO** sessions save the attached working disk (64 GiB for new sessions, 32 GiB for older snapshots). The ISO stays read-only. Files stored only in a live system’s RAM disappear.
- **VHDX** sessions save changes relative to the read-only original.
- **Restore** by selecting a snapshot and clicking **Start**. The guest cold boots. Keep the original image. Select **Original ISO** or **Original VHDX** to start fresh.

Use **Snapshots → …** to open a saved file, set the default, edit details, export a VHDX or clone a VM. **Remove from history** keeps the file. **Delete snapshot file** deletes it permanently.

**Settings → Always discard on exit** skips the prompt for future sessions. The guest title bar shows whether auto-discard applies to that session. Right-click a guest title bar for **Ask on exit for this session**, **Eject ISO** or **Send Ctrl+Alt+Del**.

The launcher stores settings and history in `launcher.json` beside the EXE. Files inside the portable folder use relative paths. Move the folder as a unit. Files elsewhere must stay at their original paths.

## PowerShell

CLI sessions discard changes unless you specify `--save` and shut down from inside the guest.

```powershell
.\pvmm.exe --help
.\pvmm.exe .\base.vhdx --cpus 4 --memory 8192 --save .\clean.pvmm
.\pvmm.exe .\base.vhdx --restore .\clean.pvmm
.\pvmm.exe --debug --boot-key-ms 1500 .\Windows11.iso
```

For a Windows DVD stuck at “Press any key”, try **Settings → Send Space 2 seconds after boot** or adjust the delay in milliseconds as above. `--debug` writes a log in the working directory. Check it for private paths before sharing.

## Build

Use a short checkout path, Git, PowerShell 7.3+, Rust 1.97+ (x64 MSVC), Visual Studio 2022 Desktop development with C++ (v143) and Windows 11 SDK 10.0.26100+. The TPM build also needs CMake, Strawberry Perl and LLVM (`llvm-nm`, `llvm-objcopy`) on PATH. In x64 Developer PowerShell, run `pwsh -File .\scripts\build.ps1 -Release` to create `target/pvmm-release.zip`. Preview the launcher alone with `cargo run --locked --example launcher`.

Pushing a tag such as `v0.1.0` publishes a GitHub Release with the tested ZIP and its SHA-256 checksum. Tags such as `v0.1.0-rc.1` create prereleases. Branch pushes and manual builds do not publish releases.

[Design and dependencies](https://github.com/sumeshi/pvmm/blob/main/docs/design.md) · [Tests and troubleshooting](https://github.com/sumeshi/pvmm/blob/main/docs/testing.md)
