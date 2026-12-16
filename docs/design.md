# Design notes

## OpenVMM integration

PVMM pins [OpenVMM 04288cf](https://github.com/microsoft/openvmm/tree/04288cfe6546dc8ebe22f7042e590a48ca8b0531), the main branch revision reviewed during development. Upstream paths below refer to that revision.

- `openvmm/openvmm/src/main.rs` links the resource and hypervisor registrations and calls `openvmm_entry::openvmm_main`. PVMM keeps the upstream entry point, build script and linker settings. The launcher starts a separate copy of the same executable for each VM. Each session runs the embedded OpenVMM engine in its own process.
- `scripts/prepare.ps1` fetches OpenVMM into a generated `target/ov-*` tree, applies `engine/openvmm.patch`, adds the root Rust crate as a path dependency and inserts `engine/player.rs` into `openvmm_entry`. Edit the source files in this repository. When updating the pin, review the revision, patch, upstream Cargo.lock, firmware version and checksums together.
- PVMM uses the configuration builder, parts of `Options` and `VmController` in `openvmm_entry/src/{cli_args,lib,storage_builder,vm_controller}.rs`. These internal APIs let PVMM reuse the upstream device tree. The player builds a fixed configuration and passes image and firmware paths as `PathBuf` values. Commas and semicolons in paths remain literal. Users cannot pass arbitrary upstream flags or access the REPL.
- The build disables upstream default features and enables `virt_whp,net_consomme,tpm`. The only hypervisor backend is WHP. Availability follows `openvmm_hypervisors/src/whp.rs`. Verify Windows features, CPU capabilities, firmware, OS build and VHDMP permissions on physical Windows 11 x64 Home and Pro hosts. Edition alone cannot establish support. PVMM uses neither Hyper-V Manager nor VMMS management APIs.
- Enabling networking with the launcher or `--network` adds user-mode NAT through `netvsp` and `net_consomme`. PVMM configures no port forwarding, shared folders, clipboard, USB or host disks. Upstream VMBus integration devices for time synchronization, KVP and shutdown remain. NAT does not restrict access to the host or LAN. Isolation against hostile guests remains untested.

## Sessions and storage

`VmmMesh::new(..., true)` creates one VM per process. OpenVMM builds the configuration, starts the VM worker and handles `Resume`. Closing the window sends `Quit` and waits for the stop event. Guest shutdown leads to `ExitRequested`. The player closes the console thread before handling the disk choice. A triple fault is an error.

- In `openvmm_entry/src/lib.rs::disk_open_inner`, `MemoryDiff` prepends a `RamDiskLayerHandle` and opens the lower layer with `read_only=true`. The layered disk uses `write_through=false`. On Windows, `openvmm_helpers/src/disk.rs` opens VHDX files through `disk_vhdmp` with the `OpenVirtualDisk` read-only option. The extension check accepts uppercase `.VHDX` to prevent raw disk handling.
- An ISO attaches as a SCSI DVD alongside a separate SCSI disk backed by `disklayer_ram`. Its contents disappear on exit unless explicitly saved. VHDX parent chains, encrypted images and network files remain unverified.
- Ordinary sessions create no disk delta file or session ledger. The OS reclaims memory and handles even after forced termination. Monitor RAM pressure. Data may remain in page files or crash dumps. PVMM cannot guarantee secure erasure.

### Disk snapshots

The Win32 launcher and CLI share `Launch`. For every launcher session and CLI sessions with `--save` or `--restore`, `SnapshotRamHandle` creates the same RAM layer and registers it with the single in-process session. The preparation script installs `engine/snapshot.rs` in `disklayer_ram`. PVMM pins the base with Windows read sharing for the session. It computes and caches SHA-256 on restore or first save. Starting from a fresh base and discarding requires no hash pass. Only standalone VHDX files are supported. Parent chains are not validated. Restoration populates a fresh RAM layer.

The `PVMMDS01` format stores the following fields in order. All integers are little-endian.

1. Eight-byte magic and the SHA-256 digest of the base image.
2. Sector size (`u32`), total sectors, `zero_after` and record count (three `u64` values).
3. Records sorted by ascending sector number, each containing a sector number (`u64`) and its data.
4. SHA-256 of all preceding bytes. This detects corruption but provides no signature or tamper protection.

By default the launcher offers **Discard** and **Save snapshot** after a successful guest power event (`PowerOff` or `Hibernate` mapped to exit code zero) or a user-requested stop confirmed by `WorkerStopped`. The latter can leave guest writes unflushed. Crashes, errors and unexpected worker exits bypass the prompt. CLI saves require an explicit path and a successful guest power event.

The session retains a reference to the RAM layer after the disk device is dropped. The save thread takes a read lock on the layer and writes a temporary file in the destination directory. It computes SHA-256 as the buffered writes reach the file. The exit dialog reports base verification and write progress separately. It syncs the file and publishes it using `persist_noclobber`. The prompt remains available for retry if the picker is cancelled or writing fails. Killing the process during a save may leave an incomplete temporary file. Process termination releases the RAM layer.

Upstream `Guide/src/user_guide/openvmm/snapshots.md` explains that full VM restoration modifies `memory.bin`. Future full resume support will require copy-on-write memory, a matching disk captured at the same stop point and verification of device configuration. The current format covers disks only.

## Windows 11 guests

The per-image Windows 11 setting selects the upstream V185 TPM 2.0 implementation and the Microsoft Windows Secure Boot template. Both default to off. The guest uses ephemeral TPM and firmware stores. Do not rely on TPM-bound credentials surviving a cold boot from a disk snapshot. Windows device encryption can require a recovery key even when restoring the correct disk.

## Display and input

Upstream graphics support configures a framebuffer and VMBus synthetic video, keyboard and mouse devices. PVMM starts no VNC worker and suppresses unused dirty rectangle notifications. On a dedicated thread, `src/display.rs` reads a `FramebufferAccess` view and uses GDI to scale a 32-bit DIB to the window. It sends scan codes and absolute coordinates from 0 to 32767 directly as `input_core::InputData`. The framebuffer limit matches the upstream 8 MiB limit. Special keys, DPI scaling and guest drivers need hardware testing.

## Firmware and distribution

Following `Guide/src/reference/devices/firmware/mu_msvm_uefi.md` and Flowey's `cfg_versions.rs`, PVMM uses `FV/MSVM.fd` from the x64 CLANGPDB build of [mu_msvm v26.0.62](https://github.com/microsoft/mu_msvm/releases/tag/v26.0.62). The loader and dedicated UEFI devices depend on this firmware. Compatibility with alternative firmware is unknown. The build script pins SHA-256 hashes for downloads. Only the build needs protoc 27.1.

OpenVMM uses MIT. The mu_msvm root license is BSD-2-Clause-Patent. The `licenses/` directory includes copyright notices, conditions and disclaimers. The package includes ThirdParty.txt with notices for Rust, the TPM libraries, OpenSSL and firmware dependencies. Refresh these notices with dependency updates. Check the Windows cargo tree with the exact build features, and review the x64 UEFI tree of msvm-patina-bins v0.3.2, mu_basecore, mu_plus and mu_crypto_release v1.1.3 separately. The package name check in build.ps1 cannot establish legal completeness. Exclude Windows PE, the ADK and all guest images from distribution. The build overwrites the staged executable resource with PVMM metadata from engine/pvmm.rc. Tag builds take their version from the Git tag. Check DLL dependencies and run on a clean Windows installation before distribution.

### UEFI keyboard input

In [mu_msvm v26.0.62](https://github.com/microsoft/mu_msvm/tree/v26.0.62/MsvmPkg), `DeviceBootManagerBeforeConsole` in `DeviceBootManagerLib.c` returns before supplying the keyboard path if VMBus child enumeration fails. `DeviceBootManagerAfterConsole` can still connect VMBus and start keyboard traffic later. MU_BASECORE's `ConPlatformDxe` registers devices matching `ConIn` for console input. Keyboard traffic alone does not prove registration.

PVMM enables the added `firmware_uefi` feature `pvmm-console` through `openvmm_resources`. During initialization of empty guest NVRAM, it seeds one synthetic keyboard device path unless an explicit `ConIn` exists. Host UEFI, `MSVM.fd` and the ISO remain unchanged. Sending an automatic boot key requires explicit opt-in.

The path follows `VmbusRoot.c`, `VmbusP.h` and `VmbusChannel.c` in `MsvmPkg/VmbusDxe`. It contains a 24-byte ACPI extended HID node, a 52-byte vendor node and a 4-byte end node. GUIDs come from OpenVMM's `uefi_specs` and `hyperv_keyboard_protocol`. Recheck the root HID and CID strings and lengths on firmware upgrades. The definition changed with mu_msvm commit `e00e132`.

## Launcher history

Win32 and GDI draw the image list, settings and snapshot graph. Parent links describe the graph only. Each snapshot restores independently with its original base. Removing a parent from history reconnects its children to the previous level. A new snapshot enters history only after a successful save.

A single launcher holds `launcher.ui.lock` per portable folder. Each VM runs independently. Closing the launcher while guests are active minimizes it. The launcher tracks child processes and refreshes history while they run. The launcher and guests hold `launcher.lock` only during history transactions. Launcher changes merge snapshots appended since the previous read. If a history update fails after a successful save, reopen the file through **Snapshots → … → Open snapshot**.

The default node belongs to each image. Deletion adjusts later indices and resets a removed default to the base. Display names and descriptions belong to the graph. Saving or moving a snapshot separately does not embed this metadata. Relative paths resolve against the executable folder regardless of the working directory. The discard preference applies to all images in this installation. The launcher passes the discard policy at spawn time. The guest title reports its current policy, including a one-session override. Later launcher changes apply to future sessions.

## Standalone disk output

Export and clone share a background writer. The writer holds the source read-only and creates a temporary sibling of the chosen output. For a VHDX it copies the base first. For an ISO snapshot it creates a dynamic VHDX matching the 64 GiB working disk or the original 32 GiB geometry of older snapshots. The restore and export paths share the checksum, base identity, geometry and sorted-sector checks. Export streams contiguous sectors in batches of up to 1 MiB into OpenVMM's `VhdxLayer`. It drains the log via `VhdxFile::close`, syncs the result and publishes it without replacing an existing path. Parent chains and snapshots with a resized zero boundary are rejected. A plain ISO clone copies the original media directly.

## Guest window commands

The title bar system menu keeps infrequent actions off the main UI. Ctrl+Alt+Del uses guest scan codes with extended Delete and reverse-order releases. The named SCSI DVD carries a `SimpleScsiDvdRequest` channel. Eject sends `ChangeMedia(None)` from a separate thread. The base file stays pinned for snapshot identity checks.

## File transfer boundary

PVMM does not implement host file transfer. A future opt-in import could copy only explicitly selected regular files to a separate read-only, non-bootable data DVD. Exclude directories, links, reparse points, network paths and alternate streams. Limit total bytes and show the final file list before insertion. Keep host paths private and expose no write-back channel. A guest can still read, copy and disclose the contents. Ejection cannot revoke copies, including copies in disk snapshots. This proposal has not been implemented or security-tested.
