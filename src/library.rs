//! GUI history. A snapshot is a complete disk delta. The parent is only
//! provenance for the graph, never a dependency required for reading a disk.
use crate::Launch;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const COLORS: [u32; 10] = [
    0x66acff, 0xff9264, 0x4fd4bd, 0xb6a2ff, 0xed80b8, 0xffcb60, 0x93cf70, 0x59d1f8, 0xfa737d,
    0xadb5c7,
];

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Library {
    pub images: Vec<Machine>,
    pub current: usize,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Machine {
    pub path: PathBuf,
    pub color: usize,
    pub cpu: u32,
    pub ram: u32,
    pub snapshots: Vec<Snapshot>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub path: PathBuf,
    // 0 is the base, snapshot numbers start at 1.
    pub parent: usize,
}

impl Machine {
    pub fn disk(&self, node: usize) -> &Path {
        if node == 0 {
            &self.path
        } else {
            &self.snapshots[node - 1].path
        }
    }
    pub fn attach(&mut self, path: PathBuf, parent: usize) -> usize {
        if let Some(index) = self.snapshots.iter().position(|s| s.path == path) {
            return index + 1;
        }
        self.snapshots.push(Snapshot { path, parent });
        self.snapshots.len()
    }
    pub fn forget(&mut self, node: usize) {
        let removed = self.snapshots.remove(node - 1);
        for s in &mut self.snapshots {
            if s.parent == node {
                s.parent = removed.parent;
            }
            if s.parent > node {
                s.parent -= 1;
            }
        }
    }
    pub fn launch(&self, node: usize, network: bool) -> Launch {
        Launch {
            image: self.path.clone(),
            cpus: self.cpu,
            memory: self.ram,
            network,
            boot_key_ms: None,
            debug: false,
            restore: (node != 0).then(|| self.disk(node).to_owned()),
            save: None,
            ask_on_exit: true,
        }
    }
    // First child continues a row. Extra children start below the entire
    // preceding subtree. Iterative traversal also handles long linear histories.
    pub fn layout(&self) -> Vec<(usize, usize)> {
        let mut children = vec![Vec::new(); self.snapshots.len() + 1];
        for (i, s) in self.snapshots.iter().enumerate() {
            children[s.parent].push(i + 1);
        }
        let mut points = vec![(0, 0); children.len()];
        let mut stack = vec![(0, 0)];
        let mut row = 0;
        while let Some((id, depth)) = stack.pop() {
            points[id] = (depth, row);
            if children[id].is_empty() {
                row += 1;
            }
            stack.extend(children[id].iter().rev().map(|&n| (n, depth + 1)));
        }
        // Center each fork between its outgoing branches (half-row units).
        for i in (0..points.len()).rev() {
            let c = &children[i];
            points[i].1 = if c.is_empty() {
                points[i].1 * 2
            } else {
                (points[c[0]].1 + points[c[c.len() - 1]].1) / 2
            };
        }
        points
    }
}

impl Library {
    pub fn select(&mut self, path: PathBuf) {
        self.current = self
            .images
            .iter()
            .position(|m| m.path == path)
            .unwrap_or_else(|| {
                self.images.push(Machine {
                    path,
                    color: self.images.len() % COLORS.len(),
                    cpu: 2,
                    ram: 4096,
                    snapshots: vec![],
                });
                self.images.len() - 1
            });
    }
    pub fn record(&mut self, launch: &Launch, path: PathBuf) {
        if let Some(m) = self.images.iter_mut().find(|m| m.path == launch.image) {
            let parent = m
                .snapshots
                .iter()
                .position(|s| Some(&s.path) == launch.restore.as_ref())
                .map_or(0, |i| i + 1);
            m.attach(path, parent);
        }
    }
    pub fn read(file: &Path) -> io::Result<Self> {
        let data = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let db: Self = serde_json::from_slice(&data)?;
        if db.current >= db.images.len().max(1)
            || db.images.iter().any(|m| {
                m.color >= COLORS.len()
                    || !(1..=64).contains(&m.cpu)
                    || !(512..=65536).contains(&m.ram)
                    || !m.ram.is_power_of_two()
                    || m.launch(0, false).boot().is_err()
                    || m.snapshots.iter().enumerate().any(|(i, s)| s.parent > i)
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid launcher history",
            ));
        }
        Ok(db)
    }
    pub fn write(&self, file: &Path) -> io::Result<()> {
        let mut new = tempfile::NamedTempFile::new_in(file.parent().unwrap())?;
        serde_json::to_writer_pretty(&mut new, self)?;
        new.as_file().sync_all()?;
        new.persist(file)?;
        Ok(())
    }
}

// Lock only while the launcher edits metadata. A running guest holds no lock.
pub(crate) fn edit<T>(
    file: &Path,
    operation: impl FnOnce(&mut Library) -> io::Result<T>,
) -> io::Result<T> {
    fs::create_dir_all(file.parent().unwrap())?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file.with_extension("lock"))?;
    lock.try_lock()
        .map_err(|_| io::Error::other("Another window is editing the launcher history."))?;
    let mut db = Library::read(file)?;
    let result = operation(&mut db)?;
    db.write(file)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_completed_branches_are_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        let vm = edit(&file, |db| {
            db.select("test.iso".into());
            db.select("image-💿.vhdx".into());
            db.select("test.iso".into());
            assert_eq!(db.images.len(), 2);
            let m = &mut db.images[0];
            m.cpu = 4;
            m.attach("A.pvmm".into(), 0);
            Ok(m.launch(1, true))
        })
        .unwrap();
        assert!(vm.network && vm.ask_on_exit && vm.save.is_none());
        assert_eq!(vm.restore.as_deref(), Some(Path::new("A.pvmm")));
        edit(&file, |db| {
            assert_eq!(db.images[0].snapshots.len(), 1);
            db.record(&vm, "B.pvmm".into());
            db.record(&vm, "C.pvmm".into());
            Ok(())
        })
        .unwrap();
        let mut db = Library::read(&file).unwrap();
        let m = &mut db.images[0];
        assert_eq!(m.layout(), [(0, 1), (1, 1), (2, 0), (2, 2)]);
        let next = m.launch(2, false);
        assert_eq!(next.cpus, 4);
        assert!(!next.network && next.save.is_none());
        assert_eq!(next.restore.as_deref(), Some(Path::new("B.pvmm")));
        m.forget(1);
        assert_eq!(m.layout(), [(0, 1), (1, 0), (1, 2)]);
    }
    #[test]
    fn reject_cyclic_graph_and_preserve_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        let mut db = Library::default();
        db.select("test.iso".into());
        db.images[0].attach("loop.pvmm".into(), 1);
        db.write(&file).unwrap();
        let old = fs::read(&file).unwrap();
        assert!(edit(&file, |_| Ok(())).is_err());
        assert_eq!(fs::read(&file).unwrap(), old);
    }
}
