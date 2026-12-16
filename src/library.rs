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

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Library {
    pub images: Vec<Machine>,
    pub current: usize,
    #[serde(default)]
    pub always_discard: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Machine {
    #[serde(default)]
    pub name: String,
    pub path: PathBuf,
    pub color: usize,
    pub cpu: u32,
    pub ram: u32,
    #[serde(default)]
    pub windows11: bool,
    pub snapshots: Vec<Snapshot>,
    #[serde(default)]
    pub default_node: usize,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub path: PathBuf,
    // 0 is the base, snapshot numbers start at 1.
    pub parent: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

impl Machine {
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            self.path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            self.name.clone()
        }
    }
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
        self.snapshots.push(Snapshot {
            path,
            parent,
            name: String::new(),
            description: String::new(),
        });
        self.snapshots.len()
    }
    pub fn title(&self, node: usize) -> String {
        if node == 0 {
            return if self
                .path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
            {
                "Original ISO"
            } else {
                "Original VHDX"
            }
            .into();
        }
        let snap = &self.snapshots[node - 1];
        if snap.name.is_empty() {
            snap.path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            snap.name.clone()
        }
    }
    pub fn forget(&mut self, node: usize) {
        let removed = self.snapshots.remove(node - 1);
        if self.default_node == node {
            self.default_node = 0;
        } else if self.default_node > node {
            self.default_node -= 1;
        }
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
            windows11: self.windows11,
            auto_discard: false,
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
                    name: String::new(),
                    path,
                    color: self.images.len() % COLORS.len(),
                    cpu: 2,
                    ram: 4096,
                    windows11: false,
                    snapshots: vec![],
                    default_node: 0,
                });
                self.images.len() - 1
            });
    }
    pub fn record(&mut self, launch: &Launch, path: PathBuf) -> io::Result<()> {
        if let Some(m) = self.images.iter_mut().find(|m| m.path == launch.image) {
            let parent = m
                .snapshots
                .iter()
                .position(|s| Some(&s.path) == launch.restore.as_ref())
                .map_or(0, |i| i + 1);
            m.attach(path, parent);
            Ok(())
        } else {
            Err(io::Error::other("The VM is no longer in the launcher."))
        }
    }
    // One launcher edits settings. Guest processes can only append snapshots.
    // Reconcile saves completed while a modal dialog or export was open.
    pub fn commit(&mut self, file: &Path, previous: &Library) -> io::Result<()> {
        edit(file, |disk| {
            for machine in &mut self.images {
                let Some(old) = previous.images.iter().find(|m| m.path == machine.path) else {
                    continue;
                };
                let Some(current) = disk.images.iter().find(|m| m.path == machine.path) else {
                    continue;
                };
                for snap in current.snapshots.iter().skip(old.snapshots.len()) {
                    let parent = current.disk(snap.parent);
                    let node = machine
                        .snapshots
                        .iter()
                        .position(|s| s.path == parent)
                        .map_or(0, |i| i + 1);
                    machine.attach(snap.path.clone(), node);
                }
            }
            *disk = self.clone();
            Ok(())
        })
    }
    // Keep runtime paths absolute. Only paths inside the portable folder
    // are relative in the JSON, independent of the working directory.
    fn paths(&mut self, convert: impl Fn(&Path) -> PathBuf) {
        for m in &mut self.images {
            m.path = convert(&m.path);
            for snap in &mut m.snapshots {
                snap.path = convert(&snap.path);
            }
        }
    }
    pub fn read(file: &Path) -> io::Result<Self> {
        let data = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut db: Self = serde_json::from_slice(&data)?;
        db.paths(|path| file.parent().unwrap().join(path));
        if db.current >= db.images.len().max(1)
            || db.images.iter().any(|m| {
                m.default_node > m.snapshots.len()
                    || m.color >= COLORS.len()
                    || !(1..=64).contains(&m.cpu)
                    || !(512..=65536).contains(&m.ram)
                    || !m.ram.is_power_of_two()
                    || m.launch(0, false).boot().is_err()
                    || m.snapshots.iter().enumerate().any(|(i, s)| {
                        s.parent > i
                            || !s
                                .path
                                .extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("pvmm"))
                    })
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
        let mut portable = self.clone();
        portable.paths(|p| {
            p.strip_prefix(file.parent().unwrap())
                .unwrap_or(p)
                .to_owned()
        });
        serde_json::to_writer_pretty(&mut new, &portable)?;
        new.as_file().sync_all()?;
        new.persist(file)?;
        Ok(())
    }
}

pub(crate) fn delete_snapshot(path: &Path) -> io::Result<()> {
    use std::io::Read;
    let meta = fs::symlink_metadata(path)?;
    let mut magic = [0; 8];
    if !meta.is_file()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pvmm"))
        || fs::File::open(path)?.read_exact(&mut magic).is_err()
        || &magic != b"PVMMDS01"
    {
        return Err(io::Error::other(
            "This is not a PVMM snapshot. Remove it from history instead.",
        ));
    }
    fs::remove_file(path)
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
    lock.lock()?;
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
            db.select(dir.path().join("test.iso"));
            db.select("image-💿.vhdx".into());
            db.select(dir.path().join("test.iso"));
            assert_eq!(db.images.len(), 2);
            let m = &mut db.images[0];
            m.cpu = 4;
            m.attach(dir.path().join("A.pvmm"), 0);
            Ok(m.launch(1, true))
        })
        .unwrap();
        assert!(vm.network && vm.ask_on_exit && vm.save.is_none());
        assert_eq!(
            vm.restore.as_deref(),
            Some(dir.path().join("A.pvmm").as_path())
        );
        edit(&file, |db| {
            assert_eq!(db.images[0].snapshots.len(), 1);
            db.record(&vm, "B.pvmm".into())?;
            db.record(&vm, "C.pvmm".into())?;
            Ok(())
        })
        .unwrap();
        let mut db = Library::read(&file).unwrap();
        let m = &mut db.images[0];
        assert_eq!(m.layout(), [(0, 1), (1, 1), (2, 0), (2, 2)]);
        let next = m.launch(2, false);
        assert_eq!(next.cpus, 4);
        assert!(!next.network && next.save.is_none());
        assert_eq!(
            next.restore.as_deref(),
            Some(dir.path().join("B.pvmm").as_path())
        );
        m.forget(1);
        assert_eq!(m.layout(), [(0, 1), (1, 0), (1, 2)]);
    }
    #[test]
    fn concurrent_saves_survive_rename_and_reindex() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher.json");
        let mut old = Library::default();
        old.select(dir.path().join("a.iso"));
        old.images[0].attach(dir.path().join("first.pvmm"), 0);
        old.images[0].attach(dir.path().join("second.pvmm"), 0);
        old.select(dir.path().join("b.vhdx"));
        old.write(&file).unwrap();
        std::thread::scope(|scope| {
            for (i, m) in old.images.iter().enumerate() {
                let vm = m.launch(if i == 0 { 2 } else { 0 }, false);
                let path = dir.path().join(format!("save{i}.pvmm"));
                let file = &file;
                scope.spawn(move || edit(file, |db| db.record(&vm, path)).unwrap());
            }
        });
        let mut edited = old.clone();
        edited.images[0].name = "Test VM".into();
        edited.images[0].forget(1);
        edited.commit(&file, &old).unwrap();
        let result = Library::read(&file).unwrap();
        assert_eq!(result.images[0].label(), "Test VM");
        assert_eq!(result.images[0].snapshots[1].parent, 1);
        assert_eq!(result.images[1].snapshots.len(), 1);
    }
    #[test]
    fn portable_defaults_and_metadata_follow_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        let other = dir.path().join("external.vhdx");
        edit(&old.join("launcher.json"), |db| {
            db.always_discard = true;
            db.select(other.clone());
            db.select(old.join("vm.iso"));
            let m = &mut db.images[1];
            m.attach(old.join("a.pvmm"), 0);
            m.attach(old.join("b.pvmm"), 1);
            m.snapshots[1].name = "Tools".into();
            m.snapshots[1].description = "Ready".into();
            m.default_node = 2;
            Ok(())
        })
        .unwrap();
        fs::rename(&old, &new).unwrap();
        let mut db = Library::read(&new.join("launcher.json")).unwrap();
        assert!(db.always_discard);
        assert_eq!(db.images[0].path, other);
        let m = &mut db.images[1];
        assert_eq!(m.path, new.join("vm.iso"));
        assert_eq!(m.default_node, 2);
        m.forget(1);
        assert_eq!(m.default_node, 1);
        assert_eq!(m.title(1), "Tools");
        assert_eq!(m.snapshots[0].description, "Ready");
        assert_eq!(m.disk(1), new.join("b.pvmm"));
        m.forget(1);
        assert_eq!(m.default_node, 0);
    }

    #[test]
    fn delete_requires_a_snapshot_and_never_deletes_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.vhdx");
        let bad = dir.path().join("bad.pvmm");
        let snapshot = dir.path().join("a.pvmm");
        fs::write(&base, b"PVMMDS01").unwrap();
        fs::write(&bad, b"not a snapshot").unwrap();
        fs::write(&snapshot, b"PVMMDS01").unwrap();
        assert!(delete_snapshot(&base).is_err());
        assert!(delete_snapshot(&bad).is_err());
        delete_snapshot(&snapshot).unwrap();
        assert!(base.is_file() && bad.is_file() && !snapshot.exists());
    }

    #[test]
    fn reject_cyclic_graph_and_preserve_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        let mut db = Library::default();
        db.select(dir.path().join("test.iso"));
        db.images[0].attach("loop.pvmm".into(), 1);
        db.write(&file).unwrap();
        let old = fs::read(&file).unwrap();
        assert!(edit(&file, |_| Ok(())).is_err());
        assert_eq!(fs::read(&file).unwrap(), old);
    }
}
