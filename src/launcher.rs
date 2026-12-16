//! Win32 launcher, separate from the guest display and VM worker.
use crate::{
    APP_NAME, Launch,
    library::{self, COLORS, Library, Machine},
};
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::OnceLock,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{Console::FreeConsole, LibraryLoader::GetModuleHandleW},
        UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};
mod details;
mod draw;
use draw::{Area, Surface};

static SESSION: OnceLock<Launch> = OnceLock::new();
static TITLE: OnceLock<String> = OnceLock::new();
static PROGRESS: std::sync::Mutex<(&'static str, u64, u64)> =
    std::sync::Mutex::new(("Preparing snapshot", 0, 0));
pub fn progress(stage: &'static str, done: u64, total: u64) {
    *PROGRESS.lock().unwrap() = (stage, done, total);
}

pub fn init_session(launch: &Launch) -> io::Result<()> {
    let _ = SESSION.set(launch.clone());
    let db = Library::read(&history()?)?;
    if let Some(m) = db.images.iter().find(|m| m.path == launch.image) {
        let _ = TITLE.set(m.label());
    }
    DISCARD.store(launch.auto_discard, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}
pub(crate) fn guest_title() -> String {
    format!(
        "{}  •  {}",
        TITLE.get().map_or("Disposable VM", String::as_str),
        if discard_on_exit() {
            "PVMM • Auto-discard on exit"
        } else {
            APP_NAME
        }
    )
}
type ExportDisk = fn(&Launch, &Path) -> Result<(), String>;
static EXPORT: OnceLock<ExportDisk> = OnceLock::new();
static DISCARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn discard_on_exit() -> bool {
    DISCARD.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn prompt_once() {
    DISCARD.store(false, std::sync::atomic::Ordering::Relaxed);
}
fn history() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("launcher.json"))
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn notice(text: &str, style: u32) {
    // SAFETY: buffers live for the call.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide(APP_NAME).as_ptr(),
            style,
        );
    }
}
pub fn error(text: &str) {
    notice(text, MB_ICONERROR);
}
pub fn has_session() -> bool {
    SESSION.get().is_some()
}

type SaveDisk = fn(&Path) -> Result<(), String>;

enum Page<'a> {
    Launcher(&'a mut Library),
    Exit {
        guest_shutdown: bool,
        write: SaveDisk,
    },
}

/// The VM has already stopped. Only an explicit discard or a completed save
/// should dismiss this prompt. Cancelling the file picker leaves the disk intact.
pub fn finish(guest_shutdown: bool, write: SaveDisk) -> io::Result<()> {
    if discard_on_exit() {
        return Ok(());
    }
    window(Page::Exit {
        guest_shutdown,
        write,
    })
}

fn saved(path: &Path) {
    if let Some(vm) = SESSION.get() {
        let result =
            history().and_then(|file| library::edit(&file, |db| db.record(vm, path.to_owned())));
        if let Err(e) = result {
            error(&format!(
                "Snapshot saved, but the history could not be updated.\n{}\n{e}",
                path.display()
            ));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Image,
    Select(usize),
    Palette,
    Color(usize),
    CpuDown,
    CpuUp,
    RamDown,
    RamUp,
    Network,
    Start,
    Restore,
    Save,
    Discard,
    SelectNode(usize),
    ZoomIn,
    ZoomOut,
    Fit,
    Rename,
    Options,
    Settings,
    SnapshotMenu,
    Forget,
    Detach,
    SetDefault,
    EditDetails,
    DeleteSnapshot,
    ToggleDiscard,
    Windows11,
    CloneVm,
    CloneIso,
    Export,
    BootKey,
    Reset,
}
use Action::*;
fn choose(hwnd: HWND, action: Action) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let ext = match action {
        Export | CloneVm => Some("vhdx"),
        CloneIso => Some("iso"),
        Save => Some("pvmm"),
        _ => None,
    };
    let suffix = wide(ext.unwrap_or_default());
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrFilter: if matches!(action, Export | CloneVm) {
            w!("Virtual hard disks\0*.vhdx\0")
        } else if action == CloneIso {
            w!("ISO images\0*.iso\0")
        } else if action == Image {
            w!("OS images\0*.iso;*.vhdx\0")
        } else {
            w!("Disk snapshots\0*.pvmm\0")
        },
        lpstrTitle: match action {
            Image => w!("Select a boot image"),
            Save => w!("Save a new snapshot"),
            CloneVm | CloneIso => w!("Choose a location for the cloned VM"),
            Export => w!("Export disk as VHDX"),
            _ => w!("Open snapshot"),
        },
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: the dialog owns no pointers beyond this call. Buffer length is in WCHARs.
    unsafe {
        let result = if ext.is_some() {
            dialog.lpstrDefExt = suffix.as_ptr();
            dialog.Flags |= OFN_NOTESTFILECREATE;
            GetSaveFileNameW(&mut dialog)
        } else {
            dialog.Flags |= OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut dialog)
        };
        if result == 0 {
            if CommDlgExtendedError() != 0 {
                error("Could not open the file dialog.");
            }
            return None;
        }
    }
    let path = PathBuf::from(OsString::from_wide(
        &buf[..buf.iter().position(|&c| c == 0)?],
    ));
    if let Some(ext) = ext
        && (path.exists()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext)))
    {
        error(&format!("Choose a new .{ext} file name."));
        return None;
    }
    Some(path)
}

struct DiskJob {
    started: std::time::Instant,
    worker: std::thread::JoinHandle<Result<(Action, PathBuf), String>>,
}

#[derive(Default)]
struct Ui {
    children: Vec<(Launch, std::process::Child)>,
    node: usize,
    job: Option<DiskJob>,
    network: bool,
    boot_key: bool,
    palette: bool,
    top: usize,
    rows: usize,
    zoom: i32,
    pan: (i32, i32),
    graph: Area,
    buttons: Vec<(Action, Area)>,
    hot: Option<Action>,
    focus: Option<Action>,
}
fn inside([x, y, w, h]: Area, (px, py): (i32, i32)) -> bool {
    (x..x + w).contains(&px) && (y..y + h).contains(&py)
}
// FreeConsole can leave unusable standard handles. A GUI guest needs none of them.
fn spawn_session(exe: &Path, args: &[OsString]) -> io::Result<std::process::Child> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS};
    let start = |flags| {
        Command::new(exe)
            .args(args)
            .current_dir(
                exe.parent()
                    .ok_or_else(|| io::Error::other("Missing executable directory"))?,
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    match start(CREATE_NO_WINDOW) {
        Err(e) if e.raw_os_error() == Some(ERROR_NOT_SUPPORTED as i32) => start(DETACHED_PROCESS)
            .map_err(|retry| {
                io::Error::other(format!(
                    "{}\nHidden launch: {e}\nDetached launch: {retry}",
                    exe.display()
                ))
            }),
        other => {
            other.map_err(|e| io::Error::other(format!("{}\nHidden launch: {e}", exe.display())))
        }
    }
}

impl Ui {
    fn session(&self, path: &Path) -> Option<&Launch> {
        self.children
            .iter()
            .map(|(vm, _)| vm)
            .find(|vm| vm.image.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
    }
    fn active(&self, path: &Path) -> bool {
        self.session(path).is_some()
    }
    fn spawn(&mut self, vm: Launch) -> io::Result<()> {
        if EXPORT.get().is_none() || self.active(&vm.image) {
            return Ok(());
        }
        let child = spawn_session(&std::env::current_exe()?, &vm.session_args())?;
        self.children.push((vm, child));
        self.network = false;
        self.boot_key = false;
        Ok(())
    }
    fn hit(&self, p: (i32, i32)) -> Option<Action> {
        self.buttons
            .iter()
            .rev()
            .find(|(_, r)| inside(*r, p))
            .map(|x| x.0)
    }
    fn start_job(
        &mut self,
        hwnd: HWND,
        action: Action,
        path: PathBuf,
        write: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) {
        // SAFETY: the owning window polls the worker without blocking the message loop.
        unsafe {
            if SetTimer(hwnd, 1, 100, None) == 0 {
                error("Could not start the disk operation.");
                return;
            }
            progress(
                if action == Save {
                    "Preparing snapshot"
                } else {
                    "Writing disk image"
                },
                0,
                0,
            );
            match std::thread::Builder::new()
                .name("disk-output".into())
                .stack_size(8 * 1024 * 1024)
                .spawn(move || {
                    write(&path)?;
                    Ok((action, path))
                }) {
                Ok(worker) => {
                    self.job = Some(DiskJob {
                        started: std::time::Instant::now(),
                        worker,
                    })
                }
                Err(e) => {
                    KillTimer(hwnd, 1);
                    error(&e.to_string());
                }
            }
        }
    }
    fn reset(&mut self, db: &Library) {
        let index = db.current;
        let top = index
            .saturating_sub(self.rows.max(1) - 1)
            .max(self.top.min(index));
        *self = Self {
            children: std::mem::take(&mut self.children),
            top,
            node: db.images.get(index).map_or(0, |m| m.default_node),
            zoom: 0,
            ..Default::default()
        };
    }
    fn add(&mut self, db: &mut Library, path: PathBuf) {
        let ext = path.extension().unwrap_or_default();
        if !path.is_file() {
            error("File not found.");
            return;
        }
        if ext.eq_ignore_ascii_case("pvmm") && !db.images.is_empty() {
            let m = &mut db.images[db.current];
            self.node = m.attach(path, 0);
            self.pan = (0, 0);
            self.zoom = 0;
        } else if ext.eq_ignore_ascii_case("iso") || ext.eq_ignore_ascii_case("vhdx") {
            db.select(path);
            self.reset(db);
        } else {
            error("Select an ISO or VHDX file.");
        }
    }
    fn activate(&mut self, hwnd: HWND, db: &mut Library, a: Action) -> Option<Launch> {
        if self.palette && !matches!(a, Color(_)) {
            self.palette = false;
            return None;
        }
        if a == Image || a == Restore {
            if let Some(path) = choose(hwnd, a) {
                self.add(db, path);
            }
            return None;
        }
        if let Select(i) = a {
            if i < db.images.len() && db.current != i {
                db.current = i;
                self.reset(db);
            }
            return None;
        }
        let m = db.images.get_mut(db.current)?;
        match a {
            Options | Settings | SnapshotMenu => {
                let items = match a {
                    Options => {
                        let mut v = vec![(Rename, "Rename VM…")];
                        if !self.active(&m.path) {
                            v.push((Forget, "Remove from list"));
                        }
                        v
                    }
                    Settings => {
                        let mut v = vec![(
                            ToggleDiscard,
                            if db.always_discard {
                                "Ask before discarding changes"
                            } else {
                                "Always discard on exit…"
                            },
                        )];
                        if !self.active(&m.path) {
                            v.push((
                                Windows11,
                                if m.windows11 {
                                    "Disable Windows 11 mode"
                                } else {
                                    "Enable Windows 11 mode…"
                                },
                            ));
                            v.push((Reset, "Reset session settings"));
                            if m.path
                                .extension()
                                .is_some_and(|x| x.eq_ignore_ascii_case("iso"))
                            {
                                v.push((
                                    BootKey,
                                    if self.boot_key {
                                        "Disable automatic Space key"
                                    } else {
                                        "Send Space 2 seconds after boot"
                                    },
                                ));
                            }
                        }
                        v
                    }
                    _ => {
                        let mut v = vec![(Restore, "Open snapshot…")];
                        if self.node != m.default_node {
                            v.push((SetDefault, "Set as default"));
                        }
                        if self.node != 0
                            || m.path
                                .extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("vhdx"))
                        {
                            v.push((Export, "Export as VHDX…"));
                        }
                        v.push((CloneVm, "Clone as new VM…"));
                        if self.node != 0 {
                            v.push((EditDetails, "Rename and edit description…"));
                            if !self.active(&m.path) {
                                v.push((Detach, "Remove from history"));
                                v.push((DeleteSnapshot, "Delete snapshot file…"));
                            }
                        }
                        v
                    }
                };
                if let Some(choice) = menu(hwnd, &items) {
                    return self.activate(hwnd, db, choice);
                }
            }
            ToggleDiscard => {
                if db.always_discard
                    || confirm(
                        hwnd,
                        "Discard changes without asking for all future VM sessions?",
                    )
                {
                    db.always_discard = !db.always_discard;
                }
            }
            Windows11 => {
                if m.windows11 {
                    m.windows11 = false;
                } else if confirm(
                    hwnd,
                    "Enable Windows Secure Boot and a temporary TPM?\n\nTPM keys are lost on exit. Disable device encryption in the guest or keep a recovery key.",
                ) {
                    m.windows11 = true;
                    m.cpu = m.cpu.max(2);
                    m.ram = m.ram.max(4096);
                }
            }
            SetDefault => m.default_node = self.node,
            Rename => match details::edit(hwnd, &m.label(), None) {
                Ok(Some((title, _))) => m.name = title,
                Ok(None) => {}
                Err(e) => error(&e.to_string()),
            },
            EditDetails if self.node != 0 => {
                let title = m.title(self.node);
                let snap = &mut m.snapshots[self.node - 1];
                match details::edit(hwnd, &title, Some(&snap.description)) {
                    Ok(Some((name, desc))) => {
                        snap.name = name;
                        snap.description = desc;
                    }
                    Ok(None) => {}
                    Err(e) => error(&e.to_string()),
                }
            }
            CloneVm | Export => {
                let Some(write) = EXPORT.get().copied() else {
                    error("Disk export is unavailable in the preview.");
                    return None;
                };
                let vm = m.launch(self.node, false);
                let action = if self.node == 0 && vm.boot() == Ok(crate::Boot::Dvd) {
                    CloneIso
                } else {
                    a
                };
                if let Some(path) = choose(hwnd, action) {
                    self.start_job(hwnd, a, path, move |path| write(&vm, path));
                }
            }
            Forget => {
                db.images.remove(db.current);
                db.current = db.current.min(db.images.len().saturating_sub(1));
                self.reset(db);
            }
            Detach | DeleteSnapshot if self.node != 0 => {
                if a == DeleteSnapshot {
                    let path = m.disk(self.node).to_owned();
                    if db
                        .images
                        .iter()
                        .flat_map(|v| &v.snapshots)
                        .filter(|s| s.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                        .count()
                        > 1
                    {
                        error(
                            "Another VM references this snapshot. Remove it from history instead.",
                        );
                        return None;
                    }
                    if !confirm(
                        hwnd,
                        &format!(
                            "Permanently delete this snapshot file? Child snapshots will be kept.\n\n{}",
                            path.display()
                        ),
                    ) {
                        return None;
                    }
                    if let Err(e) = library::delete_snapshot(&path) {
                        error(&e.to_string());
                        return None;
                    }
                }
                let m = &mut db.images[db.current];
                m.forget(self.node);
                self.node = m.default_node;
                self.pan = (0, 0);
            }
            Palette => self.palette = true,
            Color(i) => {
                m.color = i;
                self.palette = false;
                self.focus = Some(Palette);
            }
            CpuDown => m.cpu = (m.cpu - 1).max(if m.windows11 { 2 } else { 1 }),
            CpuUp => m.cpu = (m.cpu + 1).min(64),
            RamDown => m.ram = (m.ram / 2).max(if m.windows11 { 4096 } else { 512 }),
            RamUp => m.ram = (m.ram * 2).min(65536),
            Network => self.network = !self.network,
            BootKey => self.boot_key = !self.boot_key,
            Reset => {
                m.windows11 = false;
                m.cpu = 2;
                m.ram = 4096;
                self.network = false;
                self.boot_key = false;
            }
            SelectNode(i) if i <= m.snapshots.len() => {
                self.node = i;
            }
            ZoomIn | ZoomOut => {
                self.zoom = (self.zoom.max(40) + if a == ZoomIn { 10 } else { -10 }).clamp(40, 160);
            }
            Fit => {
                self.pan = (0, 0);
                self.zoom = 0;
            }
            Start if !self.active(&m.path) => {
                let mut vm = m.launch(self.node, self.network);
                vm.auto_discard = db.always_discard;
                if self.boot_key {
                    vm.boot_key_ms = Some(2000);
                }
                if let Some(path) = std::iter::once(&vm.image)
                    .chain(vm.restore.iter())
                    .find(|p| !p.is_file())
                {
                    error(&format!("File not found.\n{}", path.display()));
                } else {
                    return Some(vm);
                }
            }
            _ => {}
        }
        None
    }
}

fn confirm(hwnd: HWND, text: &str) -> bool {
    // SAFETY: the owner and both UTF-16 buffers remain valid for the modal call.
    unsafe {
        MessageBoxW(
            hwnd,
            wide(text).as_ptr(),
            w!("PVMM"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn menu(hwnd: HWND, items: &[(Action, &str)]) -> Option<Action> {
    // SAFETY: USER32 copies the labels, the menu belongs to this thread.
    unsafe {
        let h = CreatePopupMenu();
        if h.is_null() {
            return None;
        }
        for (i, (_, name)) in items.iter().enumerate() {
            AppendMenuW(h, MF_STRING, i + 1, wide(name).as_ptr());
        }
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let result = TrackPopupMenu(
            h,
            TPM_RETURNCMD | TPM_NONOTIFY,
            p.x,
            p.y,
            0,
            hwnd,
            null_mut(),
        );
        DestroyMenu(h);
        items.get((result as usize).checked_sub(1)?).map(|x| x.0)
    }
}

unsafe extern "system" fn exit_procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Alt+F4 must not silently discard a stopped session or interrupt a save.
    if msg == WM_CLOSE {
        return 0;
    }
    // SAFETY: these are the unmodified arguments from user32.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: user32 provides the matching structure for WM_GETMINMAXINFO.
    unsafe {
        match msg {
            WM_CLOSE => {
                PostMessageW(hwnd, WM_APP, 0, 0);
                0
            }
            WM_GETMINMAXINFO => {
                (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 760, y: 530 };
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

fn run(hwnd: HWND, mut page: Page<'_>) -> io::Result<()> {
    let mut ui = Ui::default();
    let exit = matches!(page, Page::Exit { .. });
    if let Page::Launcher(db) = &page {
        ui.reset(db);
    }

    let mut previous = match &page {
        Page::Launcher(db) if EXPORT.get().is_some() => Some((history()?, (**db).clone())),
        _ => None,
    };
    let mut down = None;
    let mut drag = None;
    let mut msg = MSG::default();
    // SAFETY: the HWND and paint resources are owned by the current UI thread.
    unsafe {
        if previous.is_some() && SetTimer(hwnd, 2, 600, None) == 0 {
            return Err(io::Error::last_os_error());
        }
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error()),
                0 => return Ok(()),
                _ => {}
            }
            let mut rect = RECT::default();
            GetClientRect(hwnd, &mut rect);
            let scale = if exit {
                1.0
            } else {
                (rect.right as f32 / 950.)
                    .min(rect.bottom as f32 / 642.)
                    .clamp(0.1, 1.)
            };
            let pos = |l: LPARAM| {
                (
                    (l as i16 as f32 / scale) as i32,
                    ((l >> 16) as i16 as f32 / scale) as i32,
                )
            };
            let mut action = None;
            match msg.message {
                WM_PAINT if msg.hwnd == hwnd => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    let result =
                        Surface::render(dc, rect.right, rect.bottom, scale, &page, &mut ui);
                    EndPaint(hwnd, &paint);
                    result?;
                    continue;
                }
                WM_TIMER if msg.wParam == 1 => {
                    let Some(job) = &ui.job else {
                        continue;
                    };
                    if !job.worker.is_finished() {
                        InvalidateRect(hwnd, null_mut(), 0);
                        continue;
                    }
                    KillTimer(hwnd, 1);
                    match ui.job.take().unwrap().worker.join() {
                        Ok(Ok((Save, path))) => {
                            saved(&path);
                            return Ok(());
                        }
                        Ok(Ok((CloneVm, path))) => {
                            if let Page::Launcher(db) = &mut page {
                                let source = &db.images[db.current];
                                let (cpu, ram, windows11) =
                                    (source.cpu, source.ram, source.windows11);
                                db.select(path);
                                let copy = &mut db.images[db.current];
                                copy.cpu = cpu;
                                copy.ram = ram;
                                copy.windows11 = windows11;
                                ui.reset(db);
                            }
                        }
                        Ok(Ok((_, path))) => notice(
                            &format!("Disk exported.\n{}", path.display()),
                            MB_ICONINFORMATION,
                        ),
                        Ok(Err(e)) => error(&format!(
                            "Could not write the disk file.\n{e}\nChoose another destination or retry."
                        )),
                        Err(_) => error("The disk operation failed. Please retry."),
                    }
                }
                WM_DROPFILES if ui.job.is_some() => {
                    DragFinish(msg.wParam as HDROP);
                    continue;
                }
                _ if ui.job.is_some() => {
                    DispatchMessageW(&msg);
                    continue;
                }
                WM_TIMER if msg.wParam == 2 => {
                    let (Page::Launcher(db), Some((file, last))) = (&mut page, &mut previous)
                    else {
                        continue;
                    };
                    if ui.children.is_empty() {
                        continue;
                    }
                    let count = ui.children.len();
                    ui.children
                        .retain_mut(|(_, child)| !matches!(child.try_wait(), Ok(Some(_))));
                    let mut changed = count != ui.children.len();
                    if let Ok(latest) = Library::read(file)
                        && latest != **db
                        && **db == *last
                    {
                        **db = latest;
                        *last = (**db).clone();
                        ui.zoom = 0;
                        changed = true;
                    }
                    if !changed {
                        continue;
                    }
                }
                WM_APP if !exit => {
                    if ui.children.is_empty() {
                        return Ok(());
                    }
                    ShowWindow(hwnd, SW_MINIMIZE);
                    continue;
                }
                WM_DROPFILES => {
                    let Page::Launcher(db) = &mut page else {
                        continue;
                    };
                    let drop = msg.wParam as HDROP;
                    let mut buf = vec![0; 32768];
                    let mut files = Vec::new();
                    for i in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0) {
                        let n =
                            DragQueryFileW(drop, i, buf.as_mut_ptr(), buf.len() as u32) as usize;
                        if n > 0 && n < buf.len() {
                            files.push(PathBuf::from(OsString::from_wide(&buf[..n])));
                        }
                    }
                    DragFinish(drop);
                    for path in files {
                        ui.add(db, path);
                    }
                }
                WM_KEYDOWN => match msg.wParam as u16 {
                    VK_ESCAPE if ui.palette => {
                        ui.palette = false;
                        ui.focus = Some(Palette);
                    }
                    VK_ESCAPE if !exit => {
                        PostMessageW(hwnd, WM_APP, 0, 0);
                        continue;
                    }
                    VK_TAB if !ui.buttons.is_empty() => {
                        let backwards = GetKeyState(VK_SHIFT as i32) < 0;
                        let mut choices = Vec::new();
                        for (button, _) in &ui.buttons {
                            if !choices.contains(button) {
                                choices.push(*button);
                            }
                        }
                        let n = choices.len();
                        let i = choices
                            .iter()
                            .position(|v| Some(*v) == ui.focus)
                            .unwrap_or(if backwards { 0 } else { n - 1 });
                        ui.focus = Some(choices[(i + if backwards { n - 1 } else { 1 }) % n]);
                    }
                    VK_SPACE | VK_RETURN if msg.lParam & (1 << 30) == 0 => {
                        action = ui
                            .focus
                            .filter(|a| ui.buttons.iter().any(|v| v.0 == *a))
                            .or({
                                if ui.palette || exit {
                                    None
                                } else if matches!(&page, Page::Launcher(db) if db.images.is_empty()) {
                                    Some(Image)
                                } else {
                                    Some(Start)
                                }
                            });
                    }
                    _ => continue,
                },
                WM_MOUSEWHEEL => {
                    let Page::Launcher(db) = &page else { continue };
                    let mut point = msg.pt;
                    ScreenToClient(hwnd, &mut point);
                    let up = (msg.wParam >> 16) as i16 > 0;
                    if (point.x as f32) < 236. * scale {
                        ui.top = if up {
                            ui.top.saturating_sub(1)
                        } else {
                            (ui.top + 1).min(db.images.len().saturating_sub(ui.rows))
                        };
                    } else if !ui.palette {
                        action = Some(if up { ZoomIn } else { ZoomOut });
                    }
                }
                WM_MOUSEMOVE => {
                    let p = pos(msg.lParam);
                    let next = ui.hit(p);
                    if let Some((x, y)) = drag {
                        ui.pan = (p.0 - x, p.1 - y);
                    } else {
                        SetCursor(LoadCursorW(
                            null_mut(),
                            if next.is_some() { IDC_HAND } else { IDC_ARROW },
                        ));
                        if ui.hot == next {
                            continue;
                        }
                    }
                    ui.hot = next;
                }
                WM_LBUTTONDOWN => {
                    let p = pos(msg.lParam);
                    ui.focus = None;
                    down = ui.hit(p);
                    if ui.palette && down.is_none() {
                        ui.palette = false;
                    } else if down.is_none() && inside(ui.graph, p) {
                        drag = Some((p.0 - ui.pan.0, p.1 - ui.pan.1));
                    }
                    SetCapture(hwnd);
                }
                WM_LBUTTONUP => {
                    ReleaseCapture();
                    drag = None;
                    if down.take() == ui.hit(pos(msg.lParam)) {
                        action = ui.hit(pos(msg.lParam));
                    }
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    continue;
                }
            }
            if let Some(a) = action {
                match &mut page {
                    Page::Launcher(db) => {
                        if let Some(vm) = ui.activate(hwnd, db, a)
                            && let Err(e) = ui.spawn(vm)
                        {
                            error(&format!("Could not start the VM.\n{e}"));
                        }
                    }
                    Page::Exit { write, .. } => match a {
                        Discard => return Ok(()),
                        Save => {
                            ui.focus = None;
                            if let Some(path) = choose(hwnd, Save) {
                                let write = *write;
                                ui.start_job(hwnd, Save, path, write);
                            }
                        }
                        _ => {}
                    },
                }
                if !matches!(
                    a,
                    CpuDown | CpuUp | RamDown | RamUp | Network | ZoomIn | ZoomOut
                ) {
                    ui.hot = None;
                }
            }
            if let (Page::Launcher(db), Some((file, last))) = (&mut page, &mut previous)
                && **db != *last
            {
                match db.commit(file, last) {
                    Ok(()) => *last = (**db).clone(),
                    Err(e) => {
                        **db = last.clone();
                        ui.reset(db);
                        error(&format!("Could not update the launcher history.\n{e}"));
                    }
                }
            }
            InvalidateRect(hwnd, null_mut(), 0);
        }
    }
}

fn window(page: Page<'_>) -> io::Result<()> {
    // SAFETY: class and procedure remain valid until process exit.
    unsafe {
        let exit = matches!(page, Page::Exit { .. });
        let style = if exit {
            WS_CAPTION | WS_BORDER
        } else {
            WS_OVERLAPPEDWINDOW
        };
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: if exit {
                w!("PVMMExit")
            } else {
                w!("PVMMWindow")
            },
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: if exit {
                Some(exit_procedure)
            } else {
                Some(procedure)
            },
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut area = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0);
        let mut rect = RECT {
            right: if exit { 496 } else { 1152 },
            bottom: if exit { 160 } else { 744 },
            ..Default::default()
        };
        AdjustWindowRect(&mut rect, style, 0);
        let width = (rect.right - rect.left).min((area.right - area.left - 32).max(760));
        let height = (rect.bottom - rect.top).min((area.bottom - area.top - 32).max(530));
        let hwnd = CreateWindowExW(
            if exit {
                WS_EX_APPWINDOW
            } else {
                WS_EX_ACCEPTFILES
            },
            class.lpszClassName,
            wide(if exit {
                TITLE.get().map_or(APP_NAME, String::as_str)
            } else {
                APP_NAME
            })
            .as_ptr(),
            style,
            area.left + ((area.right - area.left - width) / 2).max(0),
            area.top + ((area.bottom - area.top - height) / 2).max(0),
            width,
            height,
            null_mut(),
            null_mut(),
            class.hInstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        for (attr, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
            (DWMWA_CAPTION_COLOR, 0x1e1a19),
        ] {
            DwmSetWindowAttribute(hwnd, attr as u32, (&raw const value).cast(), 4);
        }
        ShowWindow(hwnd, SW_SHOW);
        InvalidateRect(hwnd, null_mut(), 0);
        let result = run(hwnd, page);
        DestroyWindow(hwnd);
        result
    }
}

pub fn show(export: ExportDisk) -> io::Result<()> {
    // SAFETY: only the top-level launcher detaches from the console.
    unsafe {
        FreeConsole();
    }
    let _ = EXPORT.set(export);
    let file = history()?;
    // Only one editor per portable folder. The history lock remains available
    // to guest processes, including while a modal dialog is open.
    let owner = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(file.with_extension("ui.lock"))?;
    owner
        .try_lock()
        .map_err(|_| io::Error::other("The launcher is already open."))?;
    let mut db = Library::read(&file)?;
    window(Page::Launcher(&mut db))
}

/// Used only by the standalone example. All changes stay in memory.
pub fn preview() -> io::Result<()> {
    let mut db = Library::default();
    for image in ["Windows 11.vhdx", "Ubuntu 24.04.iso", "Alpine Linux.iso"] {
        db.select(image.into());
    }
    db.current = 0;
    let m = &mut db.images[0];
    m.cpu = 4;
    m.ram = 8192;
    for (name, parent) in [
        ("Initial setup", 0),
        ("Development", 1),
        ("VS Code installed", 2),
        ("Testing", 1),
    ] {
        m.attach(format!("{name}.pvmm").into(), parent);
    }
    window(Page::Launcher(&mut db))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_launcher_starts_child() {
        let exe = std::env::current_exe().unwrap();
        if std::env::var_os("PVMM_TEST_DETACHED").is_some() {
            unsafe {
                FreeConsole();
            }
            assert!(
                spawn_session(&exe, &["--list".into()])
                    .unwrap()
                    .wait()
                    .unwrap()
                    .success()
            );
            return;
        }
        assert!(
            std::process::Command::new(exe)
                .args(["--exact", "launcher::tests::detached_launcher_starts_child"])
                .env("PVMM_TEST_DETACHED", "1")
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn switching_images_resets_session_options() {
        let mut ui = Ui::default();
        assert!(!ui.network);
        ui.network = true;
        ui.boot_key = true;
        ui.node = 1;
        ui.reset(&Library::default());
        assert!(!ui.network && !ui.boot_key);
        assert_eq!(ui.node, 0);
    }
}
