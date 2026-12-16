//! All HWND/GDI access stays on a single thread. No guest pointers reach GDI.
use crate::{Input, absolute, scan_code};
use std::{collections::BTreeSet, io, ptr::null_mut, time::Duration};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub trait Screen {
    fn resolution(&mut self) -> (u16, u16);
    fn read_line(&mut self, row: u16, dst: &mut [u8]);
}

const SEND_CAD: usize = 0x4100;
const EJECT: usize = 0x4110;
const ASK_ONCE: usize = 0x4120;
const COMMAND: u32 = WM_APP + 3;

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: created on this thread and never transferred.
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: called by user32 with a live window and its message arguments.
    unsafe {
        if msg == WM_SYSCOMMAND && matches!(w, SEND_CAD | EJECT | ASK_ONCE) {
            PostMessageW(hwnd, COMMAND, w, 0);
            return 0;
        }
        if msg == WM_CLOSE {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

impl Window {
    fn open() -> io::Result<Self> {
        // SAFETY: names are static UTF-16, class and procedure live until process exit.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(null_mut()),
                lpszClassName: w!("PVMMConsole"),
                lpfnWndProc: Some(procedure),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            let title: Vec<_> = format!("{}\0", crate::launcher::guest_title())
                .encode_utf16()
                .collect();
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1024,
                768,
                null_mut(),
                null_mut(),
                class.hInstance,
                null_mut(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(hwnd))
        }
    }

    fn client(&self) -> io::Result<RECT> {
        let mut rect = RECT::default();
        // SAFETY: the output points to a writable RECT.
        if unsafe { GetClientRect(self.0, &mut rect) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(rect)
    }

    fn paint(&self, screen: &mut impl Screen, bytes: &mut Vec<u8>) -> io::Result<()> {
        let dst = self.client()?;
        let (w, h) = screen.resolution();
        if w == 0 || h == 0 || dst.right == 0 || dst.bottom == 0 {
            return Ok(());
        }
        let stride = usize::from(w) * 4;
        let len = stride * usize::from(h);
        if len > 8 * 1024 * 1024 {
            return Err(io::Error::other(
                "guest mode exceeds the OpenVMM framebuffer",
            ));
        }
        bytes.resize(len, 0);
        for (y, row) in bytes.chunks_exact_mut(stride).enumerate() {
            screen.read_line(y as u16, row);
        }
        let bitmap = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w.into(),
                biHeight: -i32::from(h),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: top-down 32-bit DIB, width * 4 is aligned and all rows are present.
        // The DC is borrowed and released synchronously on the owning thread.
        unsafe {
            let dc = GetDC(self.0);
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            StretchDIBits(
                dc,
                0,
                0,
                dst.right,
                dst.bottom,
                0,
                0,
                w.into(),
                h.into(),
                bytes.as_ptr().cast(),
                &bitmap,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(self.0, dc);
        }
        Ok(())
    }
}

pub fn run(
    mut screen: impl Screen,
    stop: &std::sync::atomic::AtomicBool,
    eject: Option<impl Fn() -> Result<(), String> + Send + 'static>,
    ready: impl FnOnce(bool),
    mut send: impl FnMut(Input),
) -> io::Result<()> {
    let window = Window::open()?;
    // SAFETY: we just created this top-level window on the current thread.
    // Windows may deny foreground activation. Report the actual focus state.
    unsafe {
        let menu = GetSystemMenu(window.0, 0);
        AppendMenuW(menu, MF_SEPARATOR, 0, null_mut());
        AppendMenuW(menu, MF_STRING, SEND_CAD, w!("Send Ctrl+Alt+Del"));
        if eject.is_some() {
            AppendMenuW(menu, MF_STRING, EJECT, w!("Eject ISO"));
        }
        if crate::launcher::discard_on_exit() {
            AppendMenuW(
                menu,
                MF_STRING,
                ASK_ONCE,
                w!("Ask on exit for this session"),
            );
        }
        SetForegroundWindow(window.0);
        SetFocus(window.0);
        ready(GetForegroundWindow() == window.0 && GetFocus() == window.0);
    }
    let mut eject = eject;
    let mut pending: Option<std::thread::JoinHandle<Result<(), String>>> = None;
    let mut pixels = Vec::new();
    let mut held = BTreeSet::new();
    let mut pointer = (0, 0, 0);
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        if pending.as_ref().is_some_and(|job| job.is_finished()) {
            match pending.take().unwrap().join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => crate::launcher::error(&format!("Could not eject the ISO.\n{e}")),
                Err(_) => crate::launcher::error("The eject operation failed."),
            }
        }
        let mut msg = MSG::default();
        // SAFETY: user32 writes a MSG on this thread. Dispatch only those returned by PeekMessage.
        unsafe {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                match msg.message {
                    WM_QUIT => return Ok(()),
                    COMMAND if msg.wParam == SEND_CAD => {
                        for code in std::mem::take(&mut held) {
                            send(Input::Key { code, down: false });
                        }
                        for code in [0x1d, 0x38, 0xe053] {
                            send(Input::Key { code, down: true });
                        }
                        for code in [0xe053, 0x38, 0x1d] {
                            send(Input::Key { code, down: false });
                        }
                        continue;
                    }
                    COMMAND if msg.wParam == EJECT => {
                        if let Some(change) = eject.take() {
                            // Do not block console shutdown on a DVD RPC during guest power-off.
                            match std::thread::Builder::new()
                                .name("eject-iso".into())
                                .spawn(change)
                            {
                                Ok(job) => pending = Some(job),
                                Err(e) => crate::launcher::error(&e.to_string()),
                            }
                            EnableMenuItem(GetSystemMenu(window.0, 0), EJECT as u32, MF_GRAYED);
                        }
                        continue;
                    }
                    COMMAND if msg.wParam == ASK_ONCE && crate::launcher::discard_on_exit() => {
                        crate::launcher::prompt_once();
                        let title: Vec<_> = crate::launcher::guest_title()
                            .encode_utf16()
                            .chain([0])
                            .collect();
                        SetWindowTextW(window.0, title.as_ptr());
                        EnableMenuItem(GetSystemMenu(window.0, 0), ASK_ONCE as u32, MF_GRAYED);
                        continue;
                    }
                    WM_SYSKEYDOWN if msg.wParam == VK_F4 as usize => return Ok(()),
                    WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                        let code = scan_code(msg.lParam);
                        let down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
                        if down {
                            held.insert(code);
                        } else {
                            held.remove(&code);
                        }
                        send(Input::Key { code, down });
                        continue;
                    }
                    WM_MOUSEWHEEL => {
                        let delta = (msg.wParam >> 16) as i16;
                        let wheel = if delta > 0 { 8 } else { 16 };
                        send(Input::Pointer {
                            buttons: pointer.0 | wheel,
                            x: pointer.1,
                            y: pointer.2,
                        });
                    }
                    WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN
                    | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
                        let rect = window.client()?;
                        let x = absolute(msg.lParam as i16 as i32, rect.right);
                        let y = absolute((msg.lParam >> 16) as i16 as i32, rect.bottom);
                        // Synthetic mouse follows RFB order: left, middle, right.
                        let flags = msg.wParam as u8;
                        let buttons = flags & 1 | (flags & 16) >> 3 | (flags & 2) << 1;
                        if buttons != 0 {
                            SetCapture(window.0);
                        } else if pointer.0 != 0 {
                            ReleaseCapture();
                        }
                        pointer = (buttons, x, y);
                        send(Input::Pointer { buttons, x, y });
                    }
                    _ => {}
                }
                DispatchMessageW(&msg);
            }
            if GetForegroundWindow() != window.0 {
                for code in std::mem::take(&mut held) {
                    send(Input::Key { code, down: false });
                }
                if pointer.0 != 0 {
                    ReleaseCapture();
                    pointer.0 = 0;
                    send(Input::Pointer {
                        buttons: 0,
                        x: pointer.1,
                        y: pointer.2,
                    });
                }
            }
        }
        window.paint(&mut screen, &mut pixels)?;
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}
