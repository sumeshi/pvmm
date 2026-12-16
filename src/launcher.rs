//! Single-window launcher. All handles and the message loop stay on the UI thread.
use crate::Launch;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Console::FreeConsole, LibraryLoader::GetModuleHandleW},
        UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

fn notice(text: &str, style: u32) {
    let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
    // SAFETY: both strings are terminated and live for the modal call.
    unsafe {
        MessageBoxW(null_mut(), wide.as_ptr(), w!("ClausVM"), style);
    }
}
pub fn error(text: &str) {
    notice(text, MB_ICONERROR);
}
pub fn saved(path: &Path) {
    notice(
        &format!("ディスクを保存しました。\n{}", path.display()),
        MB_ICONINFORMATION,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Image,
    CpuDown,
    CpuUp,
    RamDown,
    RamUp,
    Network,
    Restore,
    Save,
    Start,
}
use Action::*;
type Area = [i32; 4]; // x, y, width, height in logical pixels
const WIDTH: i32 = 496;
const HEIGHT: i32 = 560;
const BUTTONS: [(Action, Area); 9] = [
    (Image, [28, 78, 440, 112]),
    (CpuDown, [116, 236, 34, 32]),
    (CpuUp, [194, 236, 34, 32]),
    (RamDown, [324, 236, 34, 32]),
    (RamUp, [422, 236, 34, 32]),
    (Network, [28, 282, 440, 48]),
    (Restore, [28, 372, 440, 42]),
    (Save, [28, 414, 440, 42]),
    (Start, [28, 490, 440, 46]),
];

fn choose(hwnd: HWND, action: Action) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrFilter: if action == Image {
            w!("OS イメージ\0*.iso;*.vhdx\0")
        } else {
            w!("ClausVM ディスク\0*.claus\0")
        },
        lpstrTitle: match action {
            Image => w!("起動イメージ"),
            Save => w!("新しいスナップショットの保存先"),
            _ => w!("スナップショットを開く"),
        },
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: the dialog owns no pointers beyond this call. Buffer length is in WCHARs.
    unsafe {
        let result = if action == Save {
            dialog.lpstrDefExt = w!("claus");
            dialog.Flags |= OFN_NOTESTFILECREATE;
            GetSaveFileNameW(&mut dialog)
        } else {
            dialog.Flags |= OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut dialog)
        };
        if result == 0 {
            if CommDlgExtendedError() != 0 {
                error("ファイル選択画面を開けませんでした。");
            }
            return None;
        }
    }
    let path = PathBuf::from(OsString::from_wide(
        &buf[..buf.iter().position(|&c| c == 0)?],
    ));
    if action == Save
        && (path.exists()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("claus")))
    {
        error("保存先には未使用の .claus ファイル名を指定してください。");
        return None;
    }
    Some(path)
}

fn select_image(vm: &mut Launch, path: PathBuf) {
    let old = std::mem::replace(&mut vm.image, path);
    if vm.boot().is_err() || !vm.image.is_file() {
        vm.image = old;
        error("ISO または VHDX ファイルを選んでください。");
    } else if !old.as_os_str().is_empty() && old != vm.image {
        vm.restore = None;
        vm.save = None;
    }
}

fn activate(hwnd: HWND, vm: &mut Launch, action: Action) -> bool {
    match action {
        Image => {
            if let Some(path) = choose(hwnd, Image) {
                select_image(vm, path);
            }
        }
        CpuDown => vm.cpus = (vm.cpus - 1).max(1),
        CpuUp => vm.cpus = (vm.cpus + 1).min(64),
        RamDown => vm.memory = (vm.memory / 2).max(512),
        RamUp => vm.memory = (vm.memory * 2).min(65536),
        Network => vm.network = !vm.network,
        Restore | Save => {
            let field = if action == Save {
                &mut vm.save
            } else {
                &mut vm.restore
            };
            if field.take().is_none() {
                *field = choose(hwnd, action);
            }
        }
        Start => return !vm.image.as_os_str().is_empty(),
    }
    false
}

const INK: u32 = 0x172339;
const MUTED: u32 = 0x59677e;
const BLUE: u32 = 0x315beb;
const WHITE: u32 = 0xffffff;
const LINE: u32 = 0xdfe5ef;
fn rgb(c: u32) -> u32 {
    c.swap_bytes() >> 8
}

struct Canvas(HDC);
impl Canvas {
    fn panel(&self, [x, y, w, h]: Area, r: i32, fill: u32, line: u32) {
        // SAFETY: restore both selected objects before freeing our GDI resources.
        unsafe {
            let brush = CreateSolidBrush(rgb(fill));
            let pen = CreatePen(PS_SOLID, 1, rgb(line));
            let b = SelectObject(self.0, brush);
            let p = SelectObject(self.0, pen);
            RoundRect(self.0, x, y, x + w, y + h, r * 2, r * 2);
            SelectObject(self.0, p);
            SelectObject(self.0, b);
            DeleteObject(pen);
            DeleteObject(brush);
        }
    }

    fn text(&self, [x, y, w, h]: Area, text: &str, size: i32, color: u32, center: bool) {
        let mut wide: Vec<_> = text.encode_utf16().collect();
        let mut rect = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        // SAFETY: DrawText receives an explicit length and cannot extend the buffer.
        unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                if color == MUTED { 400 } else { 600 },
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                w!("Yu Gothic UI"),
            );
            let old = SelectObject(self.0, font);
            SetTextColor(self.0, rgb(color));
            SetBkMode(self.0, TRANSPARENT as i32);
            DrawTextW(
                self.0,
                wide.as_mut_ptr(),
                wide.len() as i32,
                &mut rect,
                DT_SINGLELINE
                    | DT_VCENTER
                    | DT_END_ELLIPSIS
                    | DT_NOPREFIX
                    | if center { DT_CENTER } else { 0 },
            );
            SelectObject(self.0, old);
            DeleteObject(font);
        }
    }

    fn logo(&self) {
        // Three offset planes, drawn back to front.
        for (y, c) in [(41, 0xabc3ff), (35, 0x658cff), (29, BLUE)] {
            let points =
                [(28, y + 8), (45, y), (62, y + 8), (45, y + 16)].map(|(x, y)| POINT { x, y });
            // SAFETY: the point array and brush live through Polygon.
            unsafe {
                let brush = CreateSolidBrush(rgb(c));
                let old = SelectObject(self.0, brush);
                let pen = SelectObject(self.0, GetStockObject(NULL_PEN));
                Polygon(self.0, points.as_ptr(), 4);
                SelectObject(self.0, pen);
                SelectObject(self.0, old);
                DeleteObject(brush);
            }
        }
    }

    fn draw(&self, vm: &Launch, hot: Option<Action>, focus: Option<Action>) {
        self.panel([0, 0, WIDTH, HEIGHT], 0, 0xf7f9fc, 0xf7f9fc);
        self.logo();
        self.text([74, 19, 200, 44], "ClausVM", 24, INK, false);
        self.text([342, 26, 126, 30], "使い捨てセッション", 13, MUTED, true);
        let ready = !vm.image.as_os_str().is_empty();
        let hover = |a| hot == Some(a) || focus == Some(a);
        let accent = |a| if hover(a) { BLUE } else { INK };
        self.panel(
            BUTTONS[0].1,
            14,
            if hover(Image) { 0xe2ebff } else { 0xecf2ff },
            if hover(Image) { BLUE } else { 0xcbdafa },
        );
        let name = |p: &Path| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        self.text(
            [48, 99, 400, 36],
            &if ready {
                name(&vm.image)
            } else {
                "＋  イメージを選択".into()
            },
            19,
            BLUE,
            true,
        );
        self.text(
            [48, 136, 400, 26],
            if ready {
                "クリックして変更"
            } else {
                "ISO  または  VHDX  をここにドロップ"
            },
            13,
            MUTED,
            true,
        );
        self.text([28, 197, 220, 31], "リソース", 13, MUTED, false);
        self.panel([28, 228, 440, 102], 12, WHITE, LINE);
        self.text([44, 228, 66, 48], "CPU", 15, INK, false);
        self.text([150, 228, 44, 48], &vm.cpus.to_string(), 16, INK, true);
        self.text([263, 228, 60, 48], "メモリ", 15, INK, false);
        let ram = if vm.memory == 512 {
            "512 MB".into()
        } else {
            format!("{} GB", vm.memory / 1024)
        };
        self.text([358, 228, 64, 48], &ram, 14, INK, true);
        for (action, area) in &BUTTONS[1..5] {
            self.panel(
                *area,
                7,
                if hover(*action) { 0xe5edff } else { 0xf3f6fb },
                WHITE,
            );
            self.text(
                *area,
                if matches!(action, CpuUp | RamUp) {
                    "+"
                } else {
                    "−"
                },
                19,
                accent(*action),
                true,
            );
        }
        self.panel([44, 279, 408, 2], 0, LINE, LINE);
        self.text(
            [44, 281, 200, 46],
            "ネットワーク",
            15,
            accent(Network),
            false,
        );
        self.text(
            [335, 281, 66, 46],
            if vm.network { "オン" } else { "オフ" },
            13,
            MUTED,
            true,
        );
        self.panel(
            [408, 293, 42, 23],
            12,
            if vm.network { BLUE } else { 0x8896ab },
            WHITE,
        );
        self.panel(
            [if vm.network { 430 } else { 411 }, 296, 17, 17],
            9,
            WHITE,
            WHITE,
        );
        self.text(
            [28, 337, 300, 31],
            "ディスク スナップショット",
            13,
            MUTED,
            false,
        );
        self.panel([28, 372, 440, 84], 12, WHITE, LINE);
        self.panel([44, 413, 408, 2], 0, LINE, LINE);
        for (action, y, label, path) in [
            (Restore, 372, "復元元", &vm.restore),
            (Save, 414, "電源オフ時に保存", &vm.save),
        ] {
            self.text([44, y, 160, 42], label, 14, accent(action), false);
            if let Some(path) = path {
                self.text([208, y, 204, 42], &name(path), 14, BLUE, false);
                self.text([418, y, 34, 42], "×", 20, accent(action), true);
            } else {
                self.text([356, y, 100, 42], "選択   ›", 14, BLUE, true);
            }
        }
        self.text(
            [28, 457, 440, 30],
            if vm.save.is_some() {
                "ゲスト内でシャットダウンすると保存します。× で閉じると破棄します。"
            } else {
                "終了するとセッション中の変更は破棄されます。"
            },
            12,
            MUTED,
            true,
        );
        let color = if !ready {
            0xcbd5e6
        } else if hover(Start) {
            0x2147c9
        } else {
            BLUE
        };
        self.panel(BUTTONS[8].1, 11, color, color);
        self.text(
            BUTTONS[8].1,
            if vm.restore.is_some() {
                "復元して起動"
            } else {
                "起動する"
            },
            17,
            if ready { WHITE } else { 0x495872 },
            true,
        );
        if let Some((_, [x, y, w, h])) = BUTTONS.iter().find(|(a, _)| Some(*a) == focus) {
            let rect = RECT {
                left: x + 2,
                top: y + 2,
                right: x + w - 2,
                bottom: y + h - 2,
            };
            // SAFETY: the rectangle is valid for this paint call.
            unsafe {
                DrawFocusRect(self.0, &rect);
            }
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: user32 invokes this on the UI thread with a live window.
    unsafe {
        if msg == WM_CLOSE {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn hit(l: LPARAM) -> Option<Action> {
    let px = l as i16 as i32;
    let py = (l >> 16) as i16 as i32;
    BUTTONS
        .iter()
        .find(|(_, [x, y, w, h])| (*x..x + w).contains(&px) && (*y..y + h).contains(&py))
        .map(|v| v.0)
}

fn run(hwnd: HWND, vm: &mut Launch) -> io::Result<bool> {
    let mut focus = None;
    let mut hot = None;
    let mut down = None;
    let mut msg = MSG::default();
    // SAFETY: the window, message queue and temporary paint resources belong
    // to this thread. No Rust references are stored by the window procedure.
    unsafe {
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => return Err(io::Error::last_os_error()),
                0 => return Ok(false),
                _ => {}
            }
            let mut action = None;
            match msg.message {
                WM_PAINT if msg.hwnd == hwnd => {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut paint);
                    let back = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, WIDTH, HEIGHT);
                    let old = SelectObject(back, bitmap);
                    Canvas(back).draw(vm, hot, focus);
                    BitBlt(dc, 0, 0, WIDTH, HEIGHT, back, 0, 0, SRCCOPY);
                    SelectObject(back, old);
                    DeleteObject(bitmap);
                    DeleteDC(back);
                    EndPaint(hwnd, &paint);
                    continue;
                }
                WM_DROPFILES => {
                    let drop = msg.wParam as HDROP;
                    let mut buf = vec![0; 32768];
                    let len = DragQueryFileW(drop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
                    DragFinish(drop);
                    if len > 0 && len < buf.len() {
                        select_image(vm, OsString::from_wide(&buf[..len]).into());
                    }
                }
                WM_KEYDOWN => match msg.wParam as u16 {
                    VK_ESCAPE => return Ok(false),
                    VK_TAB => {
                        let backwards = GetKeyState(VK_SHIFT as i32) < 0;
                        let count = BUTTONS.len();
                        let index = BUTTONS
                            .iter()
                            .position(|(a, _)| Some(*a) == focus)
                            .unwrap_or(if backwards { 0 } else { count - 1 });
                        focus = Some(
                            BUTTONS[(index + if backwards { count - 1 } else { 1 }) % count].0,
                        );
                    }
                    VK_SPACE | VK_RETURN => {
                        action = focus.or(Some(if vm.image.as_os_str().is_empty() {
                            Image
                        } else {
                            Start
                        }))
                    }
                    _ => continue,
                },
                WM_MOUSEMOVE => {
                    let next = hit(msg.lParam);
                    SetCursor(LoadCursorW(
                        null_mut(),
                        if next.is_some() { IDC_HAND } else { IDC_ARROW },
                    ));
                    if next == hot {
                        continue;
                    }
                    hot = next;
                }
                WM_LBUTTONDOWN => {
                    focus = None;
                    down = hit(msg.lParam);
                    SetCapture(hwnd);
                }
                WM_LBUTTONUP => {
                    ReleaseCapture();
                    if down.take() == hit(msg.lParam) {
                        action = hit(msg.lParam);
                    }
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    continue;
                }
            }
            if let Some(a) = action
                && activate(hwnd, vm, a)
            {
                return Ok(true);
            }
            InvalidateRect(hwnd, null_mut(), 0);
        }
    }
}

pub fn show() -> io::Result<Option<Launch>> {
    let mut vm = Launch {
        image: PathBuf::new(),
        cpus: 2,
        memory: 4096,
        network: false,
        debug: false,
        boot_key_ms: None,
        restore: None,
        save: None,
    };
    // SAFETY: no-argument mode has no CLI output. The class and procedure
    // remain valid until process exit, the HWND is destroyed before VM launch.
    unsafe {
        FreeConsole();
        let class = WNDCLASSW {
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: w!("ClausLauncher"),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rect = RECT {
            right: WIDTH,
            bottom: HEIGHT,
            ..Default::default()
        };
        AdjustWindowRect(&mut rect, style, 0);
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class.lpszClassName,
            w!("ClausVM"),
            style | WS_VISIBLE,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            ((GetSystemMetrics(SM_CYSCREEN) - height) / 2).max(0),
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
        InvalidateRect(hwnd, null_mut(), 0);
        let result = run(hwnd, &mut vm);
        DestroyWindow(hwnd);
        Ok(result?.then_some(vm))
    }
}
