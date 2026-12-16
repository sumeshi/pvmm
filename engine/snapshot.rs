//! Compiled in disklayer_ram so the sparse sector map stays private.
use crate::{LazyRamDiskLayer, RamDiskLayer, RamState, resolver::RamDiskLayerResolver};
use anyhow::{Context, ensure};
use disk_backend_resources::layer::SnapshotRamHandle;
use disk_layered::{
    LayerAttach,
    resolve::{ResolveDiskLayerParameters, ResolvedDiskLayer},
};
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};
use vm_resource::{ResolveResource, kind::DiskLayerHandleKind};

const MAGIC: &[u8; 8] = b"PVMMDS01";
/// Capacity of a fresh ISO session scratch disk.
pub const ISO_DISK_BYTES: u64 = 64 << 30;

/// Older ISO sessions used a 32 GiB scratch disk. Only select between known
/// geometries here. Records::open verifies the entire file before applying data.
pub fn iso_disk_bytes(restore: Option<&Path>) -> anyhow::Result<u64> {
    let Some(path) = restore else {
        return Ok(ISO_DISK_BYTES);
    };
    let mut header = [0u8; 52];
    open_pinned(path)?.read_exact(&mut header)?;
    ensure!(&header[..8] == MAGIC, "unknown snapshot format");
    let size = u32::from_le_bytes(header[40..44].try_into().unwrap());
    let count = u64::from_le_bytes(header[44..52].try_into().unwrap());
    ensure!(
        size == 512 && (count == 1 << 26 || count == 1 << 27),
        "unsupported ISO disk geometry"
    );
    Ok(count * 512)
}

struct Disk {
    state: Arc<RwLock<RamState>>,
    size: u32,
}

// One process, one guest, one writable disk. Only the dedicated handle
// below can bind the session, never a firmware or incidental RAM disk.
struct Session {
    base: File,
    identity: OnceLock<[u8; 32]>,
    restore: Option<PathBuf>,
    save: Option<PathBuf>,
    disk: OnceLock<Disk>,
}
static SESSION: OnceLock<Session> = OnceLock::new();

type Progress = fn(&'static str, u64, u64);
fn quiet(_: &'static str, _: u64, _: u64) {}

fn digest(input: impl Read) -> std::io::Result<[u8; 32]> {
    hash_input(input, 0, quiet)
}

fn hash_input(mut input: impl Read, total: u64, report: Progress) -> std::io::Result<[u8; 32]> {
    let mut done = 0;
    report("Checking base image", done, total);
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
        done += n as u64;
        report("Checking base image", done, total);
    }
}

impl Session {
    // The base handle denies writes and replacement throughout the session.
    // Only hash it if the user actually restores or saves a snapshot.
    fn identity(&self, report: Progress) -> anyhow::Result<[u8; 32]> {
        if let Some(hash) = self.identity.get() {
            return Ok(*hash);
        }
        let mut file = &self.base;
        file.rewind()?;
        let hash = hash_input(file, file.metadata()?.len(), report)?;
        Ok(*self.identity.get_or_init(|| hash))
    }
}

/// Keep the file unchanged between hashing and consuming its contents on Windows.
pub fn open_pinned(path: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    options.read(true).open(path)
}

/// Pin the exact image used for this session.
pub fn begin(base: &Path, restore: Option<PathBuf>, save: Option<PathBuf>) -> anyhow::Result<()> {
    if let Some(path) = &save {
        ensure!(
            !path.try_exists()?,
            "choose a new snapshot file: {}",
            path.display()
        );
        ensure!(
            path.parent().is_some_and(Path::is_dir),
            "snapshot folder does not exist"
        );
    }
    let file = open_pinned(base)?;
    SESSION
        .set(Session {
            base: file,
            identity: OnceLock::new(),
            restore,
            save,
            disk: OnceLock::new(),
        })
        .map_err(|_| anyhow::anyhow!("snapshot session already active"))
}

/// Honor a CLI save request only after guest power-off.
pub fn finish() -> anyhow::Result<Option<&'static Path>> {
    let Some(session) = SESSION.get() else {
        return Ok(None);
    };
    let Some(path) = session.save.as_deref() else {
        return Ok(None);
    };
    save_to(path)?;
    Ok(Some(path))
}

/// The player calls this after power-off or after the worker has stopped.
/// Keep the layer alive across failed attempts and never replace an existing file.
pub fn save_to(path: &Path) -> anyhow::Result<()> {
    save_with_progress(path, quiet)
}

/// Report byte counts for each phase. Only a successful return means the file is published.
pub fn save_with_progress(path: &Path, report: fn(&'static str, u64, u64)) -> anyhow::Result<()> {
    let session = SESSION.get().context("missing snapshot session")?;
    let disk = session
        .disk
        .get()
        .context("snapshot disk was not attached")?;
    disk.write(path, session.identity(report)?, report)
}

// Hash the bytes actually written, including short writes. Buffer above this
// writer so large deltas need only one sequential pass and no second disk read.
struct Output<'a> {
    file: &'a mut File,
    hash: Sha256,
    done: u64,
    total: u64,
    report: Progress,
}
impl Write for Output<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.hash.update(&buf[..n]);
        self.done += n as u64;
        (self.report)("Writing disk changes", self.done, self.total);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Disk {
    fn write(&self, path: &Path, identity: [u8; 32], report: Progress) -> anyhow::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("missing folder")?)?;
        let hash = {
            let state = self.state.read();
            let total = 68 + (8 + u64::from(self.size)) * state.data.len() as u64;
            report("Writing disk changes", 0, total);
            let mut out = BufWriter::with_capacity(
                1024 * 1024,
                Output {
                    file: temp.as_file_mut(),
                    hash: Sha256::new(),
                    done: 0,
                    total,
                    report,
                },
            );
            out.write_all(MAGIC)?;
            out.write_all(&identity)?;
            out.write_all(&self.size.to_le_bytes())?;
            for value in [
                state.sector_count,
                state.zero_after,
                state.data.len() as u64,
            ] {
                out.write_all(&value.to_le_bytes())?;
            }
            for (sector, data) in &state.data {
                out.write_all(&sector.to_le_bytes())?;
                out.write_all(data)?;
            }
            out.flush()?;
            let output = out.into_inner().map_err(|e| e.into_error())?;
            ensure!(output.done == total, "snapshot length mismatch");
            output.hash.finalize()
        };
        report("Finalizing snapshot", 0, 0);
        temp.write_all(&hash)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }

    fn restore(&self, path: &Path, identity: [u8; 32]) -> anyhow::Result<()> {
        let mut state = self.state.write();
        let mut records = Records::open(path, identity, self.size, state.sector_count)?;
        state.zero_after = records.zero_after;
        let mut buf = Vec::new();
        while let Some(sector) = records.read_run(&mut buf, self.size as usize)? {
            state
                .data
                .insert(sector, std::mem::take(&mut buf).into_boxed_slice());
        }
        Ok(())
    }
}

/// Validated sparse disk records shared by RAM restore and offline export.
pub struct Records {
    input: BufReader<File>,
    size: usize,
    sectors: u64,
    zero_after: u64,
    remaining: u64,
    next: Option<u64>,
}

impl Records {
    /// Check image identity and geometry before streaming records into a standalone VHDX.
    pub fn for_export(path: &Path, base: File, size: u32, sectors: u64) -> anyhow::Result<Self> {
        let records = Self::open(path, digest(base)?, size, sectors)?;
        ensure!(
            records.zero_after == sectors,
            "Export of resized disks is unsupported"
        );
        Ok(records)
    }

    fn open(
        path: &Path,
        identity: [u8; 32],
        sector_size: u32,
        sector_count: u64,
    ) -> anyhow::Result<Self> {
        fn read<const N: usize>(r: &mut impl Read) -> std::io::Result<[u8; N]> {
            let mut bytes = [0; N];
            r.read_exact(&mut bytes)?;
            Ok(bytes)
        }
        let mut file = open_pinned(path)?;
        let len = file.metadata()?.len();
        ensure!(len >= 100, "incomplete disk snapshot");
        let hash = digest((&mut file).take(len - 32))?;
        ensure!(hash == read::<32>(&mut file)?, "snapshot checksum mismatch");
        file.rewind()?;
        let mut input = BufReader::new(file);
        ensure!(&read::<8>(&mut input)? == MAGIC, "unknown snapshot format");
        ensure!(
            read::<32>(&mut input)? == identity,
            "snapshot requires the original image (SHA-256 differs)"
        );

        let size = u32::from_le_bytes(read(&mut input)?);
        let sectors = u64::from_le_bytes(read(&mut input)?);
        let zero = u64::from_le_bytes(read(&mut input)?);
        let count = u64::from_le_bytes(read(&mut input)?);
        ensure!(
            size == sector_size && sectors == sector_count && zero <= sectors,
            "disk geometry mismatch"
        );
        ensure!(
            count <= sectors && count.checked_mul(8 + u64::from(size)) == Some(len - 100),
            "invalid sector count"
        );
        let mut records = Self {
            input,
            size: size as usize,
            sectors,
            zero_after: zero,
            remaining: count,
            next: None,
        };
        records.advance()?;
        Ok(records)
    }

    fn advance(&mut self) -> anyhow::Result<()> {
        if self.remaining == 0 {
            self.next = None;
        } else {
            let mut buf = [0; 8];
            self.input.read_exact(&mut buf)?;
            let index = u64::from_le_bytes(buf);
            ensure!(
                index < self.sectors && self.next.is_none_or(|prev| index > prev),
                "invalid sector index"
            );
            self.next = Some(index);
            self.remaining -= 1;
        }
        Ok(())
    }

    /// Combine adjacent sectors into a bounded write.
    pub fn read_run(&mut self, bytes: &mut Vec<u8>, limit: usize) -> anyhow::Result<Option<u64>> {
        let Some(start) = self.next else {
            return Ok(None);
        };
        ensure!(self.size > 0 && self.size <= limit, "invalid sector size");
        bytes.clear();
        while let Some(index) = self.next {
            let n = bytes.len();
            if index != start + (n / self.size) as u64 || n + self.size > limit {
                break;
            }
            bytes.resize(n + self.size, 0);
            self.input.read_exact(&mut bytes[n..])?;
            self.advance()?;
        }
        Ok(Some(start))
    }
}

struct SnapshotLayer(LazyRamDiskLayer);
impl LayerAttach for SnapshotLayer {
    type Error = anyhow::Error;
    type Layer = RamDiskLayer;
    async fn attach(
        self,
        lower: Option<disk_layered::DiskLayerMetadata>,
    ) -> anyhow::Result<RamDiskLayer> {
        let session = SESSION.get().context("missing snapshot session")?;
        let layer = if lower.is_none() {
            self.0.with_len(iso_disk_bytes(session.restore.as_deref())?)
        } else {
            self.0
        };
        let layer = layer.attach(lower).await?;
        let disk = Disk {
            state: layer.state.clone(),
            size: layer.sector_size,
        };
        if let Some(path) = &session.restore {
            disk.restore(path, session.identity(quiet)?)
                .context("restore disk snapshot")?;
        }
        session
            .disk
            .set(disk)
            .map_err(|_| anyhow::anyhow!("duplicate snapshot disk"))?;
        Ok(layer)
    }
}

impl ResolveResource<DiskLayerHandleKind, SnapshotRamHandle> for RamDiskLayerResolver {
    type Output = ResolvedDiskLayer;
    type Error = std::convert::Infallible;
    fn resolve(
        &self,
        resource: SnapshotRamHandle,
        _: ResolveDiskLayerParameters<'_>,
    ) -> Result<Self::Output, Self::Error> {
        let mut layer = LazyRamDiskLayer::new();
        if let Some(len) = resource.0 {
            layer = layer.with_len(len);
        }
        Ok(ResolvedDiskLayer::new(SnapshotLayer(layer)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_batches_contiguous_records_without_filling_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.pvmm");
        for size in [512, 4096] {
            let disk = Disk {
                state: RamDiskLayer::new_with_sector_size(65536, size)
                    .unwrap()
                    .state,
                size,
            };
            for index in [1, 2, 3, 9] {
                disk.state
                    .write()
                    .data
                    .insert(index, vec![index as u8; size as usize].into());
            }
            let file = path.with_extension(size.to_string());
            disk.write(&file, [0; 32], quiet).unwrap();
            let mut records = Records::open(&file, [0; 32], size, 65536 / u64::from(size)).unwrap();
            let mut buf = Vec::new();
            let limit = 2 * size as usize;
            for (start, len) in [(1, 2), (3, 1), (9, 1)] {
                assert_eq!(records.read_run(&mut buf, limit).unwrap(), Some(start));
                assert_eq!(buf.len(), len * size as usize);
                for (i, sector) in buf.chunks_exact(size as usize).enumerate() {
                    assert!(sector.iter().all(|&b| b == start as u8 + i as u8));
                }
            }
            assert_eq!(records.read_run(&mut buf, limit).unwrap(), None);
        }
    }

    #[test]
    fn legacy_iso_geometry() {
        assert_eq!(iso_disk_bytes(None).unwrap(), 64 << 30);
        let tmp = tempfile::tempdir().unwrap();
        for gib in [32u64, 64, 128] {
            let path = tmp.path().join(format!("{gib}.pvmm"));
            let disk = Disk {
                state: RamDiskLayer::new_with_sector_size(gib << 30, 512)
                    .unwrap()
                    .state,
                size: 512,
            };
            disk.write(&path, [1; 32], quiet).unwrap();
            let bytes = iso_disk_bytes(Some(&path));
            if gib == 128 {
                assert!(bytes.is_err());
            } else {
                assert_eq!(bytes.unwrap(), gib << 30);
            }
        }
    }

    #[test]
    fn sparse_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pvmm");
        for size in [512, 4096] {
            let new = || Disk {
                state: RamDiskLayer::new_with_sector_size(65536, size)
                    .unwrap()
                    .state,
                size,
            };
            let disk = new();
            disk.state.write().zero_after = 9;
            disk.state
                .write()
                .data
                .insert(4, vec![9; size as usize].into());
            let path = path.with_extension(size.to_string());
            static STEPS: std::sync::Mutex<Vec<(&str, u64, u64)>> =
                std::sync::Mutex::new(Vec::new());
            disk.write(&path, [1; 32], |stage, done, total| {
                STEPS.lock().unwrap().push((stage, done, total));
            })
            .unwrap();
            let original = std::fs::read(&path).unwrap();
            let len = original.len() - 32;
            assert_eq!(digest(&original[..len]).unwrap(), original[len..]);
            let steps = std::mem::take(&mut *STEPS.lock().unwrap());
            assert_eq!(steps[0], ("Writing disk changes", 0, len as u64));
            assert_eq!(
                steps[steps.len() - 2],
                ("Writing disk changes", len as u64, len as u64)
            );
            assert_eq!(steps.last(), Some(&("Finalizing snapshot", 0, 0)));
            assert!(disk.write(&path, [2; 32], quiet).is_err());
            assert!(new().restore(&path, [2; 32]).is_err());
            for _ in 0..2 {
                let copy = new();
                copy.restore(&path, [1; 32]).unwrap();
                assert_eq!(copy.state.read().zero_after, 9);
                assert_eq!(copy.state.read().data, disk.state.read().data);
                copy.state.write().data.clear();
            }
            assert_eq!(std::fs::read(&path).unwrap(), original);
            std::fs::write(&path, &original[1..]).unwrap();
            assert!(new().restore(&path, [1; 32]).is_err());
        }
    }
}
