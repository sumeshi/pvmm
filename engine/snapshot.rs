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

fn digest(mut input: impl Read) -> std::io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

impl Session {
    // The base handle denies writes and replacement throughout the session.
    // Only hash it if the user actually restores or saves a snapshot.
    fn identity(&self) -> anyhow::Result<[u8; 32]> {
        if let Some(hash) = self.identity.get() {
            return Ok(*hash);
        }
        let mut file = &self.base;
        file.rewind()?;
        let hash = digest(file)?;
        Ok(*self.identity.get_or_init(|| hash))
    }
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
    let mut options = File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let file = options.read(true).open(base)?;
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
    let session = SESSION.get().context("missing snapshot session")?;
    let disk = session
        .disk
        .get()
        .context("snapshot disk was not attached")?;
    disk.write(path, session.identity()?)
}

impl Disk {
    fn write(&self, path: &Path, identity: [u8; 32]) -> anyhow::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("missing folder")?)?;
        {
            let state = self.state.read();
            let mut out = BufWriter::new(&mut temp);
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
        }
        temp.rewind()?;
        let hash = digest(&mut temp)?;
        temp.write_all(&hash)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }

    fn restore(&self, path: &Path, identity: [u8; 32]) -> anyhow::Result<()> {
        fn read<const N: usize>(r: &mut impl Read) -> std::io::Result<[u8; N]> {
            let mut bytes = [0; N];
            r.read_exact(&mut bytes)?;
            Ok(bytes)
        }
        let mut file = File::open(path)?;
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
        let mut state = self.state.write();
        let size = u32::from_le_bytes(read(&mut input)?);
        let sectors = u64::from_le_bytes(read(&mut input)?);
        let zero = u64::from_le_bytes(read(&mut input)?);
        let count = u64::from_le_bytes(read(&mut input)?);
        ensure!(
            size == self.size && sectors == state.sector_count && zero <= sectors,
            "disk geometry mismatch"
        );
        ensure!(
            count <= sectors && count.checked_mul(8 + u64::from(size)) == Some(len - 100),
            "invalid sector count"
        );
        state.zero_after = zero;
        for _ in 0..count {
            let sector = u64::from_le_bytes(read(&mut input)?);
            ensure!(
                sector < sectors
                    && state
                        .data
                        .last_key_value()
                        .is_none_or(|(&prev, _)| sector > prev),
                "invalid sector index"
            );
            let mut bytes = vec![0; size as usize];
            input.read_exact(&mut bytes)?;
            state.data.insert(sector, bytes.into_boxed_slice());
        }
        Ok(())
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
        let layer = self.0.attach(lower).await?;
        let disk = Disk {
            state: layer.state.clone(),
            size: layer.sector_size,
        };
        if let Some(path) = &session.restore {
            disk.restore(path, session.identity()?)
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
            disk.write(&path, [1; 32]).unwrap();
            let original = std::fs::read(&path).unwrap();
            assert!(disk.write(&path, [2; 32]).is_err());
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
