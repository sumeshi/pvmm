# PVMM — Portable VMM

PVMM is a disposable VM player for Windows 11 x64, written in Rust and built on OpenVMM. Open an ISO or VHDX, run a guest and decide whether to keep its disk changes when the session ends. Each session starts with a new writable layer in RAM. Networking is off by default.

**Use trusted test images only.** PVMM is under development. Isolation against malicious guests has not been evaluated.

## Quick start

1. Enable CPU virtualization in BIOS or UEFI. In **Turn Windows features on or off**, enable **Windows Hypervisor Platform** (`HypervisorPlatform`) and restart Windows. Hardware validation is pending for both Home and Pro.
2. Open a successful [Windows x64 build](https://github.com/sumeshi/clausvm/actions/workflows/windows.yml) for your commit. Under **Artifacts**, download **pvmm-windows-x64** and extract the entire ZIP. Keep `MSVM.fd` next to `pvmm.exe`. Supply your own guest OS.
3. Double-click `pvmm.exe`. Drop an ISO or VHDX onto the window or click **Open image**. Adjust CPU and memory, then click **Start**. Use Tab or Shift+Tab to move, Space or Enter to select and Esc to exit the launcher.
4. Shut down from inside the guest for a clean exit. Closing the guest window or pressing Alt+F4 stops the VM immediately. A guest reboot keeps changes in the current session.
5. When the VM stops, choose **Discard** to drop the changes or **Save snapshot** to keep a disk snapshot. You do not need to choose a destination before boot.

Guests need x64 UEFI and Hyper-V synthetic device support. Defaults are 2 vCPUs, 4096 MiB of RAM and no network adapter. An ISO boots from a read-only DVD with a blank 32 GiB disk attached. A VHDX boots with a writable layer over the read-only base. Disk writes consume additional host memory.

## Launcher

Switch images in the sidebar. Click the circle next to the image name to choose one of ten colors. Networking resets to off when you open the launcher or switch images.

- **Settings → Always discard on exit** skips the exit prompt for all GUI sessions. To restore the prompt, choose **Ask before discarding changes**. To keep just one session, right-click the guest title bar and choose **Ask on exit for this session** before shutting down.
- Right-click the guest title bar for **Send Ctrl+Alt+Del** or **Eject ISO**. Ejection affects the current session only. Unmount live media in the guest first. Removing a live OS's installation media can interrupt it. The original ISO is still required to restore its snapshots.

### Portable storage

Extract PVMM into a writable folder. The GUI stores settings, snapshot labels, descriptions and history in `launcher.json` next to `pvmm.exe`. A sibling `launcher.lock` coordinates access. Choose any local folder for your images, snapshots, exports and clones. Files under the executable folder use relative paths. Move the entire folder together to keep those links working. External files use absolute paths and must remain accessible.

Earlier versions kept history in `%LOCALAPPDATA%\PVMM`. To reuse it, close PVMM and copy that folder's `launcher.json` beside the executable before the first launch. Existing paths remain valid if the files have not moved. Protect this folder and its metadata as you would the VM images. A portable installation can still leave Windows activity records.

## Disk snapshots

- **Save** — Shut down inside the guest so it can flush writes. Click **Save snapshot** and choose a new `.pvmm` file. Cancelling the file picker or encountering a write error returns you to the choice. Keep PVMM open until the save completes. Existing snapshots are never overwritten.
- **Discard** — Click **Discard** to end the session without writing a snapshot. Any snapshot used to start the session stays intact.
- **Restore** — Select the same ISO or VHDX, choose a snapshot in the graph and click **Restore and start**. Saving at the end of that session creates a branch. Use **Open snapshot** to import a file or select **Base image** to start fresh.
- **Scope** — The guest always cold boots. Snapshots exclude memory, CPU, device and UEFI state. For ISO sessions, only the extra 32 GiB disk is saved. The ISO is attached again on restore. Files in a live OS RAM filesystem disappear.

With prompts enabled, closing the guest window or pressing Alt+F4 also offers the choice after the worker stops. Treat that disk like one after a power loss. It may be inconsistent or missing recent writes. Killing the PVMM process skips the prompt and loses unsaved changes.

PVMM hashes the entire base image when restoring or on the first save, which can take time. Restoring requires enough host RAM for the full disk delta. Snapshot files are unencrypted. Only load trusted files. Files created before the PVMM rename are incompatible.

### Manage snapshots

Select a graph node, then open the **…** menu beside its details.

- **Set as default** selects that state when reopening PVMM or switching back to the image. Select **Base image** and set it as default to clear a snapshot preference. Choosing another node for a single boot leaves the default unchanged.
- **Rename and edit description** changes the display name and notes in the launcher. The snapshot filename and contents stay unchanged.
- **Remove from history** keeps the file. **Delete snapshot file** permanently removes it after confirmation. Children remain usable and move up one level. Removing the default reverts to the base.
- **Export as VHDX** writes an independent disk to a new location. For an ISO snapshot, this exports the 32 GiB working disk. A live ISO alone has no installed disk to export. A working disk needs a bootable OS to start independently.
- **Clone as new VM** also adds the output to the sidebar with the source CPU and memory settings and a fresh history. Cloning a bare ISO copies the ISO. Cloning a VHDX or snapshot writes a standalone VHDX. The clone remains disposable and networking starts off.

Export and cloning leave the original untouched. Allow enough free space for the output. A clone can contain the same guest identifiers and personal data as its source.

## PowerShell

CLI sessions never show the exit prompt. Use `--save` to save on guest shutdown. Closing the guest window discards changes even with `--save`.

```powershell
.\pvmm.exe --help
.\pvmm.exe C:\images\alpine.iso
.\pvmm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
.\pvmm.exe C:\images\base.vhdx --save .\clean.pvmm
.\pvmm.exe C:\images\base.vhdx --restore .\clean.pvmm
.\pvmm.exe C:\images\base.vhdx --restore .\clean.pvmm --save .\next.pvmm
```

## Windows ISO stuck at “Press any key”

The guest window opens before the VM starts running. Click the window and press a key. If the guest does not respond, close the window and try a timed Space key.

```powershell
.\pvmm.exe --debug --boot-key-ms 1500 .\Windows11.iso
```

For ISO boots, `--boot-key-ms` sends one Space press and release to the guest 100–5000 ms after the VM resume call returns. It does not detect the prompt. The key can arrive too early or reach a later screen. Use it only with images that prompt for a key. Automatic input is off by default. The launcher offers a two-second delay under **Settings**.

## Startup diagnostics

Add `--debug` to your normal command in a writable directory. This works with the packaged executable.

```powershell
.\pvmm.exe --debug .\alpine-standard-3.25.1-x86_64.iso
```

PVMM prints the path to `pvmm-<timestamp>-<pid>.log` in the working directory. The log includes the Windows build, WHP function availability, VM settings, startup progress, errors and Rust panic backtraces. Routine tracing stops at 16 MiB. Fatal errors can still be appended. Review logs for personal information such as local paths before sharing. Without `--debug`, PVMM creates no log file.

Windows 10 may lack required WHP functions. PVMM targets Windows 11 x64. See the [diagnostic guide](docs/testing.md).

## Build locally

Install Git, PowerShell 7.3 or later, stable x64 MSVC Rust 1.97 or later, Visual Studio 2022 Desktop development with C++ (v143) and Windows 11 SDK 10.0.26100 or later. Use a short checkout path. In x64 Developer PowerShell, run the following from the repository root. The first build needs access to GitHub and crates.io.

```powershell
pwsh -File .\scripts\build.ps1
.\target\portable-debug\pvmm.exe C:\images\alpine.iso
.\target\portable-debug\pvmm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
```

Run `cargo run --locked --example launcher` to preview the UI without building OpenVMM.

Run `pwsh -File .\scripts\build.ps1 -Release` for an optimized build. Outputs are `target/portable-release/` and `target/pvmm-release.zip`. DLL and license reviews are pending before distribution.

GitHub Actions builds on pushes to `main` except documentation-only changes, or manually via **Run workflow**. Artifacts expire after 14 days. CI runs unit and integration tests, extracts the ZIP, opens and closes the launcher and runs `--help`. Guest boot still needs testing on Windows 11 hardware.

- [OpenVMM integration and design decisions](docs/design.md)
- [Test procedures and results](docs/testing.md)
