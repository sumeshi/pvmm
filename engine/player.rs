//! Adapter compiled inside openvmm_entry. Only typed paths reach the disk builder.
use crate::cli_args::{DiskCliKind, Options};
#[cfg(windows)]
use crate::vm_controller::{VmControllerEvent, VmControllerRpc};
use anyhow::Context;
use clap::Parser;
#[cfg(windows)]
use input_core::{InputData, KeyboardData, MouseData};
use pvmm::{Boot, Launch};
#[cfg(windows)]
use pvmm::{Input, display};
use std::path::PathBuf;

// Export never attaches a guest disk or registers a process-wide RAM session.
// Write a private sibling file, drain the VHDX log, then publish without clobbering.
#[cfg(any(windows, test))]
fn export_disk(launch: &Launch, dest: &std::path::Path) -> anyhow::Result<()> {
    use disk_layered::LayerIo;
    use disklayer_vhdx::{VhdxLayer, io::BlockingFile};
    use guestmem::GuestMemory;
    use scsi_buffers::OwnedRequestBuffers;
    use std::io::{Seek, Write};

    let iso = launch.boot().map_err(anyhow::Error::msg)? == Boot::Dvd;
    let copy_iso = iso && launch.restore.is_none();
    let ext = if copy_iso { "iso" } else { "vhdx" };
    anyhow::ensure!(
        dest.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            && !dest.try_exists()?,
        "Choose a new .{ext} file"
    );
    let mut base = disklayer_ram::snapshot::open_pinned(&launch.image)?;
    let mut temp =
        tempfile::NamedTempFile::new_in(dest.parent().context("missing destination folder")?)?;
    if !iso || copy_iso {
        std::io::copy(&mut base, &mut temp)?;
        temp.flush()?;
        base.rewind()?;
    }
    if !copy_iso {
        let file = BlockingFile::new(temp.as_file().try_clone()?);
        crate::DefaultPool::run_with(async |driver| -> anyhow::Result<()> {
            if iso {
                let mut params = vhdx::CreateParams {
                    disk_size: disklayer_ram::snapshot::iso_disk_bytes(launch.restore.as_deref())?,
                    ..Default::default()
                };
                vhdx::create(&file, &mut params).await?;
            }
            let disk = vhdx::VhdxFile::open(file.clone()).writable(&driver).await?;
            anyhow::ensure!(
                !disk.has_parent(),
                "Only standalone VHDX files can be cloned"
            );
            let layer = VhdxLayer::new(disk, file, false);
            if let Some(path) = &launch.restore {
                let size = layer.sector_size();
                let mut records = disklayer_ram::snapshot::Records::for_export(
                    path,
                    base,
                    size,
                    layer.sector_count(),
                )?;
                const BATCH: usize = 1024 * 1024;
                let memory = GuestMemory::allocate(BATCH);
                let mut bytes = Vec::with_capacity(BATCH);
                while let Some(start) = records.read_run(&mut bytes, BATCH)? {
                    memory.write_at(0, &bytes)?;
                    let buffers = OwnedRequestBuffers::linear(0, bytes.len(), false);
                    layer.write(&buffers.buffer(&memory), start, false).await?;
                }
            }
            layer.sync_cache().await?;
            layer.close().await?;
            Ok(())
        })?;
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dest)?;
    Ok(())
}

pub fn parse_launch() -> anyhow::Result<Launch> {
    #[cfg(windows)]
    if std::env::args_os().len() == 1 {
        pvmm::launcher::show(|vm, path| export_disk(vm, path).map_err(|e| format!("{e:#}")))?;
        std::process::exit(0);
    }
    let launch = Launch::parse();
    #[cfg(windows)]
    if launch.ask_on_exit {
        pvmm::launcher::init_session(&launch)?;
    }
    if launch.debug {
        pvmm::diagnostics::start().context("create debug log in current directory")?;
        pvmm::diagnostics::record(format_args!(
            "cpus={} memory_mib={} network={} boot={:?}",
            launch.cpus,
            launch.memory,
            launch.network,
            launch.boot()
        ));
        #[cfg(windows)]
        {
            use whp::is_supported as api;
            pvmm::diagnostics::record(format_args!(
                "Windows {:?}",
                windows_version::OsVersion::current()
            ));
            macro_rules! probe {
                ($($name:ident),+) => {
                    $(pvmm::diagnostics::record(format_args!("{}={}", stringify!($name), api::$name()));)+
                }
            }
            probe!(
                WHvSuspendPartitionTime,
                WHvResumePartitionTime,
                WHvGetVirtualProcessorCpuidOutput,
                WHvResetPartition,
                WHvAdviseGpaRange,
                WHvMapGpaRange2,
                WHvCreateNotificationPort,
                WHvDeleteNotificationPort,
                WHvCreateTrigger,
                WHvGetVirtualProcessorState,
                WHvSetVirtualProcessorState,
                WHvGetVirtualProcessorXsaveState,
                WHvSetVirtualProcessorXsaveState,
                WHvRegisterPartitionDoorbellEvent,
                WHvUnregisterPartitionDoorbellEvent
            );
        }
    }
    Ok(launch)
}

pub fn options(mut launch: Launch) -> anyhow::Result<Options> {
    launch.image = std::path::absolute(&launch.image)?;
    let firmware = pvmm::firmware(&std::env::current_exe()?);
    anyhow::ensure!(firmware.is_file(), "missing {}", firmware.display());
    anyhow::ensure!(
        launch.image.is_file(),
        "not a file: {}",
        launch.image.display()
    );
    launch.boot().map_err(anyhow::Error::msg)?;
    if needs_snapshot_layer(&launch) {
        disklayer_ram::snapshot::begin(
            &launch.image,
            launch
                .restore
                .as_ref()
                .map(std::path::absolute)
                .transpose()?,
            launch.save.as_ref().map(std::path::absolute).transpose()?,
        )?;
    }
    configure(launch, firmware)
}

fn needs_snapshot_layer(launch: &Launch) -> bool {
    launch.ask_on_exit || launch.save.is_some() || launch.restore.is_some()
}

fn configure(launch: Launch, firmware: PathBuf) -> anyhow::Result<Options> {
    let boot = launch.boot().map_err(anyhow::Error::msg)?;
    // Reuse OpenVMM defaults and validation. Never forward raw guest paths or
    // user options through its disk specification / command line grammar.
    let mut opt = Options::try_parse_from([
        "pvmm",
        "--hypervisor",
        "whp",
        "--uefi",
        "--gfx",
        "--single-process",
        "--com1",
        "none",
        "--vmbus-scsi",
        "id=scsi0",
        "--guest-shutdown-action",
        "exit",
        "--guest-crash-action",
        "exit:1",
        "--memory",
        &format!("{}M", launch.memory),
    ])?;
    opt.uefi.as_mut().context("UEFI required")?.firmware = Some(firmware);
    if launch.windows11 {
        anyhow::ensure!(
            launch.cpus >= 2 && launch.memory >= 4096,
            "Windows 11 mode requires at least 2 CPUs and 4096 MiB"
        );
        opt.tpm = Some(crate::cli_args::TpmVersionCli::V185);
        opt.secure_boot = true;
        opt.secure_boot_template = Some(crate::cli_args::SecureBootTemplateCli::Windows);
    }
    opt.processors = launch.cpus;
    opt.boot_key_ms = launch.boot_key_ms;
    opt.nic = launch.network;
    let snapshot = needs_snapshot_layer(&launch);
    let file = DiskCliKind::File {
        path: launch.image,
        create_with_len: None,
        direct: false,
    };
    match boot {
        Boot::Dvd => {
            let mut dvd: crate::cli_args::DiskCli = "mem:1G,dvd,on=scsi0".parse()?;
            dvd.kind = file;
            opt.disk.push(dvd);
            let mut disk: crate::cli_args::DiskCli = "mem:1G,on=scsi0".parse()?;
            disk.kind = if snapshot {
                DiskCliKind::SnapshotRam(None)
            } else {
                DiskCliKind::Memory(disklayer_ram::snapshot::ISO_DISK_BYTES)
            };
            opt.disk.push(disk);
        }
        Boot::Overlay => {
            let mut disk: crate::cli_args::DiskCli = "mem:1G,on=scsi0".parse()?;
            disk.kind = if snapshot {
                DiskCliKind::SnapshotRam(Some(Box::new(file)))
            } else {
                DiskCliKind::MemoryDiff(Box::new(file))
            };
            opt.disk.push(disk);
        }
    }
    Ok(opt)
}

#[cfg(windows)]
struct Frame(framebuffer::View);
#[cfg(windows)]
impl display::Screen for Frame {
    fn resolution(&mut self) -> (u16, u16) {
        self.0.resolution()
    }
    fn read_line(&mut self, row: u16, dst: &mut [u8]) {
        self.0.read_line(row, dst)
    }
}

#[cfg(windows)]
pub async fn play(
    frame: framebuffer::FramebufferAccess,
    input: mesh::Sender<InputData>,
    vm_rpc: mesh::Sender<openvmm_defs::rpc::VmRpc>,
    boot_key_ms: Option<u32>,
    dvd: Option<mesh::Sender<scsidisk_resources::SimpleScsiDvdRequest>>,
    controller: mesh::Sender<VmControllerRpc>,
    mut events: mesh::Receiver<VmControllerEvent>,
) -> anyhow::Result<i32> {
    use mesh::rpc::RpcSend;
    use openvmm_defs::rpc::VmRpc;
    let (ready, opened) = mesh::oneshot();
    let boot_input = input.clone();
    let (done, closed) = mesh::oneshot();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let console_stop = stop.clone();
    std::thread::Builder::new()
        .name("console".into())
        .spawn(move || {
            let result = frame.view().and_then(|view| {
                let mut first_key = true;
                display::run(
                    Frame(view),
                    &console_stop,
                    dvd.map(|tx| {
                        move || {
                            futures::executor::block_on(tx.call_failable(
                                scsidisk_resources::SimpleScsiDvdRequest::ChangeMedia,
                                None,
                            ))
                            .map_err(|e| format!("{e:#}"))
                        }
                    }),
                    |focused| ready.send(focused),
                    |event| {
                        if first_key && matches!(event, Input::Key { down: true, .. }) {
                            first_key = false;
                            tracing::debug!("console received first key press");
                        }
                        input.send(match event {
                            Input::Key { code, down } => {
                                InputData::Keyboard(KeyboardData { code, make: down })
                            }
                            Input::Pointer { buttons, x, y } => InputData::Mouse(MouseData {
                                button_mask: buttons,
                                x,
                                y,
                            }),
                        })
                    },
                )
            });
            done.send(result.map_err(|e| e.to_string()));
        })?;
    // Firmware can start its short DVD prompt immediately after Resume.
    // If opening the console failed, preserve the original Win32 error.
    let focused = match opened.await {
        Ok(focused) => focused,
        Err(_) => {
            closed.await?.map_err(anyhow::Error::msg)?;
            anyhow::bail!("console closed before VM startup")
        }
    };
    tracing::debug!(focused, "console ready, resuming VM");
    vm_rpc.call(VmRpc::Resume, ()).await?;
    if let Some(ms) = boot_key_ms {
        std::thread::Builder::new()
            .name("dvd-boot-key".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms.into()));
                tracing::debug!(ms, "sending one ISO boot key to guest");
                for make in [true, false] {
                    boot_input.send(InputData::Keyboard(KeyboardData { code: 0x39, make }));
                }
            })?;
    }
    // Wait for a guest power event or confirmation that Quit stopped the worker.
    use futures::future::{Either, select};
    let mut console = Some(closed);
    loop {
        let event = if let Some(closed) = console.take() {
            match select(closed, std::pin::pin!(events.recv())).await {
                Either::Left((result, _)) => {
                    controller.send(VmControllerRpc::Quit);
                    result?.map_err(anyhow::Error::msg)?;
                    continue;
                }
                Either::Right((event, closed)) => {
                    console = Some(closed);
                    event?
                }
            }
        } else {
            events.recv().await?
        };
        match event {
            VmControllerEvent::ExitRequested { code } => {
                if code == 0 {
                    let guest_shutdown = console.is_some();
                    if let Some(closed) = console.take() {
                        stop.store(true, std::sync::atomic::Ordering::Relaxed);
                        let _ = closed.await;
                    }
                    finish_session(guest_shutdown)?;
                }
                return Ok(code);
            }
            VmControllerEvent::WorkerStopped { error: Some(e) }
            | VmControllerEvent::GuestHalt(e) => anyhow::bail!("{e}"),
            VmControllerEvent::WorkerStopped { error: None } => {
                anyhow::ensure!(console.is_none(), "VM stopped unexpectedly");
                finish_session(false)?;
                return Ok(0);
            }
            VmControllerEvent::VncWorkerStopped { .. } => anyhow::bail!("unexpected VNC worker"),
        }
    }
}

#[cfg(windows)]
fn finish_session(guest_shutdown: bool) -> anyhow::Result<()> {
    use disklayer_ram::snapshot;
    if pvmm::launcher::has_session() {
        pvmm::launcher::finish(guest_shutdown, |path| {
            snapshot::save_with_progress(path, pvmm::launcher::progress)
                .map_err(|e| format!("{e:#}"))
        })?;
    } else if guest_shutdown {
        if let Some(path) = snapshot::finish().context("save disk snapshot")? {
            tracing::info!(path = %path.display(), "saved disk snapshot");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    vm_resource::register_static_resolvers! {
        disk_layered::resolver::LayeredDiskResolver,
        disklayer_ram::resolver::RamDiskLayerResolver,
        disklayer_vhdx::resolver::VhdxDiskLayerResolver,
        #[cfg(windows)]
        disk_vhdmp::VhdmpDiskResolver,
    }
    use super::*;
    #[test]
    fn iso_key_delay_reaches_player_options() {
        let launch = Launch::try_parse_from(["pvmm", "boot.iso", "--boot-key-ms", "1500"]).unwrap();
        let opt = configure(launch, "MSVM.fd".into()).unwrap();
        assert_eq!(opt.boot_key_ms, Some(1500));
        assert!(opt.gfx && !opt.paused);
    }

    #[test]
    fn disposable_devices() {
        for name in ["base.VHDX", "install.iso"] {
            let opt = configure(
                Launch::try_parse_from(["pvmm", name]).unwrap(),
                "MSVM.fd".into(),
            )
            .unwrap();
            opt.validate_vm_options().unwrap();
            assert!(!opt.nic && opt.net.is_empty() && !opt.vnc.vnc && opt.single_process);
            assert_eq!(opt.memory_size(), 4096 << 20);
            if name.ends_with(".iso") {
                assert!(opt.disk[0].is_dvd && opt.disk[0].read_only);
                assert!(matches!(opt.disk[1].kind, DiskCliKind::Memory(_)));
            } else {
                assert_eq!(opt.disk.len(), 1);
                assert!(matches!(opt.disk[0].kind, DiskCliKind::MemoryDiff(_)));
            }
        }
    }

    #[test]
    fn windows11_is_opt_in() {
        let mut vm = Launch::try_parse_from(["pvmm", "image.iso"]).unwrap();
        let plain = configure(vm.clone(), "MSVM.fd".into()).unwrap();
        assert!(plain.tpm.is_none() && !plain.secure_boot);
        assert!(matches!(plain.disk[1].kind,DiskCliKind::Memory(len) if len==64<<30));
        vm.windows11 = true;
        let opt = configure(vm.clone(), "MSVM.fd".into()).unwrap();
        opt.validate_vm_options().unwrap();
        assert!(opt.secure_boot && opt.tpm == Some(crate::cli_args::TpmVersionCli::V185));
        assert!(matches!(
            opt.secure_boot_template,
            Some(crate::cli_args::SecureBootTemplateCli::Windows)
        ));
        vm.cpus = 1;
        assert!(configure(vm, "MSVM.fd".into()).is_err());
    }

    #[test]
    fn launcher_can_save_without_a_preselected_path() {
        for name in ["base.VHDX", "install.iso"] {
            let mut launch = Launch::try_parse_from(["pvmm", name]).unwrap();
            launch.ask_on_exit = true;
            let opt = configure(launch, "MSVM.fd".into()).unwrap();
            opt.validate_vm_options().unwrap();
            if name.ends_with(".iso") {
                assert!(opt.disk[0].is_dvd && opt.disk[0].read_only);
                assert!(matches!(opt.disk[1].kind, DiskCliKind::SnapshotRam(None)));
            } else {
                assert!(matches!(
                    opt.disk[0].kind,
                    DiskCliKind::SnapshotRam(Some(_))
                ));
            }
        }
    }

    #[test]
    fn build_iso_devices_with_and_without_network() {
        crate::DefaultPool::run_with(async |driver| {
            let dir = tempfile::tempdir().unwrap();
            let firmware = dir.path().join("MSVM.fd");
            let iso = dir.path().join("a,b;example.iso");
            std::fs::write(&firmware, []).unwrap();
            std::fs::write(&iso, [0; 4096]).unwrap();
            for network in [false, true] {
                let opt = configure(
                    Launch {
                        image: iso.clone(),
                        cpus: 3,
                        memory: 2048,
                        debug: false,
                        boot_key_ms: None,
                        save: None,
                        ask_on_exit: false,
                        auto_discard: false,
                        windows11: false,
                        restore: None,
                        network,
                    },
                    firmware.clone(),
                )
                .unwrap();
                let mesh = crate::VmmMesh::new(&driver, true).unwrap();
                let (config, resources) =
                    crate::vm_config_from_command_line(driver.clone(), &mesh, &opt)
                        .await
                        .unwrap();
                let has = |id: &str| {
                    config
                        .vmbus_devices
                        .iter()
                        .any(|(_, device)| device.id() == id)
                };
                assert!(matches!(config.load_mode, crate::LoadMode::Uefi { .. }));
                assert_eq!(config.processor_topology.proc_count, 3);
                assert!(resources.framebuffer_access.is_some());
                assert!(resources.dvd_rpc.is_some());
                for id in ["keyboard", "mouse", "video", "scsi"] {
                    assert!(has(id), "{id}");
                }
                assert_eq!(has("netvsp"), network);
                assert_eq!(resources.consomme_rpc.is_some(), network);
                drop(config);
                drop(resources);
                mesh.shutdown().await;
            }
        });
    }

    #[test]
    fn vhdx_write_is_private_to_one_session() {
        use disk_backend::resolve::{ResolveDiskParameters, ResolvedDisk};
        use disklayer_vhdx::io::BlockingFile;
        use guestmem::GuestMemory;
        use scsi_buffers::OwnedRequestBuffers;
        use vm_resource::ResourceResolver;
        use vmcore::vm_task::{SingleDriverBackend, VmTaskDriverSource};

        crate::DefaultPool::run_with(async |driver| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("base.VHDX");
            let mut params = vhdx::CreateParams {
                disk_size: 64 << 20,
                ..Default::default()
            };
            vhdx::create(&BlockingFile::open(&path, false).unwrap(), &mut params)
                .await
                .unwrap();
            let before = std::fs::read(&path).unwrap();
            let source = VmTaskDriverSource::new(SingleDriverBackend::new(driver.clone()));
            let resolver = ResourceResolver::new();
            for session in 0..2 {
                let opt = configure(
                    Launch {
                        image: path.clone(),
                        cpus: 2,
                        memory: 1024,
                        debug: false,
                        boot_key_ms: None,
                        save: None,
                        ask_on_exit: false,
                        auto_discard: false,
                        windows11: false,
                        restore: None,
                        network: false,
                    },
                    "MSVM.fd".into(),
                )
                .unwrap();
                let spec = &opt.disk[0];
                let handle = crate::disk_open(&spec.kind, spec.read_only).await.unwrap();
                let ResolvedDisk(disk) = resolver
                    .resolve(
                        handle,
                        ResolveDiskParameters {
                            read_only: spec.read_only,
                            driver_source: &source,
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    disk.sector_count() * u64::from(disk.sector_size()),
                    64 << 20
                );
                let memory = GuestMemory::allocate(512);
                let read = OwnedRequestBuffers::linear(0, 512, true);
                let mut buf = [0xff; 512];
                disk.read_vectored(&read.buffer(&memory), 8).await.unwrap();
                memory.read_at(0, &mut buf).unwrap();
                assert_eq!(buf, [0; 512], "old writes survived");
                if session == 0 {
                    memory.write_at(0, &[0x5a; 512]).unwrap();
                    disk.write_vectored(
                        &OwnedRequestBuffers::linear(0, 512, false).buffer(&memory),
                        8,
                        false,
                    )
                    .await
                    .unwrap();
                    memory.write_at(0, &[0; 512]).unwrap();
                    disk.read_vectored(&read.buffer(&memory), 8).await.unwrap();
                    memory.read_at(0, &mut buf).unwrap();
                    assert_eq!(buf, [0x5a; 512]);
                }
                drop(disk);
                assert!(
                    std::fs::read(&path).unwrap() == before,
                    "base image changed"
                );
            }
        });
    }

    fn verify_export(path: &std::path::Path, marker: u8) {
        use disklayer_vhdx::io::BlockingFile;
        use vhdx::{AsyncFile, ReadRange};
        crate::DefaultPool::run_with(async |_| {
            let file = BlockingFile::open(path, true).unwrap();
            let disk = vhdx::VhdxFile::open(file.clone())
                .read_only()
                .await
                .unwrap();
            assert_eq!(disk.disk_size(), 64 << 30);
            assert!(!disk.has_parent());
            let mut ranges = vec![];
            let _guard = disk.resolve_read(42 * 512, 512, &mut ranges).await.unwrap();
            let ReadRange::Data { file_offset, .. } = ranges[0] else {
                panic!("missing marker")
            };
            let data = file.read_into(file_offset, vec![0; 512]).await.unwrap();
            assert_eq!(data, vec![marker; 512]);
        });
    }

    #[test]
    fn iso_snapshot_sessions() {
        use disk_backend::resolve::{ResolveDiskParameters, ResolvedDisk};
        use guestmem::GuestMemory;
        use scsi_buffers::OwnedRequestBuffers;
        use vm_resource::ResourceResolver;
        use vmcore::vm_task::{SingleDriverBackend, VmTaskDriverSource};

        // Each guest owns the process-wide session until it exits.
        let Some(dir) = std::env::var_os("PVMM_TEST_SESSION_DIR") else {
            let tmp = tempfile::tempdir().unwrap();
            let iso = tmp.path().join("image.iso");
            let saved = tmp.path().join("disk.pvmm");
            std::fs::write(&iso, b"test image").unwrap();
            let mut original = None;
            for phase in [
                "save",
                "discard",
                "late-save",
                "restore",
                "branch",
                "reopen-branch",
                "vhdx",
                "restore",
            ] {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "player::tests::iso_snapshot_sessions"])
                    .env("PVMM_TEST_SESSION_DIR", tmp.path())
                    .env("PVMM_TEST_PHASE", phase)
                    .status()
                    .unwrap();
                assert!(status.success());
                let bytes = std::fs::read(&saved).unwrap();
                assert_eq!(original.get_or_insert_with(|| bytes.clone()), &bytes);
                assert_eq!(std::fs::read(&iso).unwrap(), b"test image");
                if phase == "save" {
                    let mut vm = Launch::try_parse_from(["pvmm", "image.iso"]).unwrap();
                    vm.image = iso.clone();
                    vm.restore = Some(saved.clone());
                    let dest = tmp.path().join("export.vhdx");
                    export_disk(&vm, &dest).unwrap();
                    assert!(export_disk(&vm, &dest).is_err());
                    verify_export(&dest, 7);
                    vm.image = dest.clone();
                    vm.restore = None;
                    let clone = tmp.path().join("clone.vhdx");
                    export_disk(&vm, &clone).unwrap();
                    verify_export(&clone, 7);
                    std::fs::remove_file(clone).unwrap();
                    vm.restore = Some(saved.clone());
                    let wrong = tmp.path().join("wrong.vhdx");
                    assert!(export_disk(&vm, &wrong).is_err());
                    assert!(!wrong.exists());
                }
                if phase == "vhdx" {
                    let mut vm = Launch::try_parse_from(["pvmm", "export.vhdx"]).unwrap();
                    vm.image = tmp.path().join("export.vhdx");
                    vm.restore = Some(tmp.path().join("delta.pvmm"));
                    let merged = tmp.path().join("merged.vhdx");
                    export_disk(&vm, &merged).unwrap();
                    verify_export(&merged, 9);
                    verify_export(&vm.image, 7);
                }
                if phase == "discard" {
                    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 3);
                }
                if phase == "late-save" {
                    assert_eq!(std::fs::read(tmp.path().join("late.pvmm")).unwrap(), bytes);
                }
            }
            return;
        };
        let dir = PathBuf::from(dir);
        let phase = std::env::var("PVMM_TEST_PHASE").unwrap();
        let save = phase == "save";
        let branch = dir.join("branch.pvmm");
        let path = dir.join("disk.pvmm");
        let mut launch = Launch::try_parse_from(["pvmm", "image.iso"]).unwrap();
        launch.image = dir.join(if phase == "vhdx" {
            "export.vhdx"
        } else {
            "image.iso"
        });
        launch.save = save.then(|| path.clone());
        launch.ask_on_exit = matches!(phase.as_str(), "discard" | "late-save" | "branch" | "vhdx");
        launch.restore = match phase.as_str() {
            "save" | "discard" | "late-save" | "vhdx" => None,
            "reopen-branch" => Some(branch.clone()),
            _ => Some(path.clone()),
        };
        disklayer_ram::snapshot::begin(&launch.image, launch.restore.clone(), launch.save.clone())
            .unwrap();
        let opt = configure(launch, "MSVM.fd".into()).unwrap();
        crate::DefaultPool::run_with(async |driver| {
            let source = VmTaskDriverSource::new(SingleDriverBackend::new(driver.clone()));
            let handle = crate::disk_open(&opt.disk.last().unwrap().kind, false)
                .await
                .unwrap();
            let ResolvedDisk(disk) = ResourceResolver::new()
                .resolve(
                    handle,
                    ResolveDiskParameters {
                        read_only: false,
                        driver_source: &source,
                    },
                )
                .await
                .unwrap();
            let mem = GuestMemory::allocate(512);
            disk.read_vectored(&OwnedRequestBuffers::linear(0, 512, true).buffer(&mem), 42)
                .await
                .unwrap();
            let mut buf = [0xff; 512];
            mem.read_at(0, &mut buf).unwrap();
            let expected = match phase.as_str() {
                "save" | "discard" | "late-save" => 0,
                "reopen-branch" => 9,
                _ => 7,
            };
            assert_eq!(buf, [expected; 512]);
            mem.write_at(0, &[if expected == 0 { 7 } else { 9 }; 512])
                .unwrap();
            disk.write_vectored(
                &OwnedRequestBuffers::linear(0, 512, false).buffer(&mem),
                42,
                false,
            )
            .await
            .unwrap();
            drop(disk);
            if phase == "late-save" {
                disklayer_ram::snapshot::save_to(&dir.join("late.pvmm")).unwrap();
            }
            if phase == "vhdx" {
                disklayer_ram::snapshot::save_to(&dir.join("delta.pvmm")).unwrap();
            }
            if phase == "branch" {
                // A failed save after worker teardown must leave the disk available for retry.
                assert!(disklayer_ram::snapshot::save_to(&path).is_err());
                disklayer_ram::snapshot::save_to(&branch).unwrap();
            }
            assert_eq!(
                disklayer_ram::snapshot::finish().unwrap(),
                save.then_some(path.as_path())
            );
        });
    }
}
