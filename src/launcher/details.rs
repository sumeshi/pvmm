//! Modal snapshot metadata editor. The OS handles focus, text editing and IME.
use super::*;
use windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT;

const NAME: i32 = 100;
const DESCRIPTION: i32 = 101;

pub(super) fn edit(
    owner: HWND,
    name: &str,
    description: &str,
) -> io::Result<Option<(String, String)>> {
    // Standard DLGTEMPLATE followed by six DWORD-aligned DLGITEMTEMPLATEs.
    // Values are dialog units so the layout follows the system font scaling.
    let style =
        WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_SETFONT | DS_MODALFRAME | DS_CENTER) as u32;
    let mut words = vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        6,
        0,
        0,
        268,
        150,
        0,
        0,
    ];
    words.extend(wide("Snapshot details"));
    words.push(10);
    words.extend(wide("Segoe UI"));
    let edit = WS_TABSTOP | WS_BORDER;
    for (class, id, text, [x, y, w, h], flags) in [
        (0x82, -1, "Name", [12, 9, 244, 12], 0),
        (
            0x81,
            NAME,
            "",
            [12, 23, 244, 16],
            edit | ES_AUTOHSCROLL as u32,
        ),
        (0x82, -1, "Description", [12, 47, 244, 12], 0),
        (
            0x81,
            DESCRIPTION,
            "",
            [12, 61, 244, 49],
            edit | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        ),
        (0x80, IDCANCEL, "Cancel", [126, 121, 61, 18], WS_TABSTOP),
        (
            0x80,
            IDOK,
            "Save",
            [195, 121, 61, 18],
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        ),
    ] {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        let flags = flags | WS_CHILD | WS_VISIBLE;
        words.extend([
            flags as u16,
            (flags >> 16) as u16,
            0,
            0,
            x,
            y,
            w,
            h,
            id as u16,
            0xffff,
            class,
        ]);
        words.extend(wide(text));
        words.push(0);
    }
    words.push(0);
    let aligned: Vec<u32> = words
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| p[0] as u32 | ((p[1] as u32) << 16))
        .collect();
    let mut fields = (name.to_owned(), description.to_owned());
    // SAFETY: the template and fields live until the synchronous dialog returns.
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(null_mut()),
            aligned.as_ptr().cast(),
            owner,
            Some(dialog),
            (&raw mut fields) as LPARAM,
        )
    };
    match result {
        -1 => Err(io::Error::last_os_error()),
        1 => Ok(Some(fields)),
        _ => Ok(None),
    }
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    // SAFETY: WM_INITDIALOG receives the pointer from edit. No borrow of the
    // fields is held while dispatching a nested dialog message.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l);
                let (name, desc) = (*(l as *const (String, String))).clone();
                for (id, text, limit) in [(NAME, name, 255), (DESCRIPTION, desc, 2048)] {
                    SendDlgItemMessageW(hwnd, id, EM_SETLIMITTEXT, limit, 0);
                    SetDlgItemTextW(hwnd, id, wide(&text).as_ptr());
                }
                let dark = 1u32;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as _,
                    (&raw const dark).cast(),
                    4,
                );
                1
            }
            WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let dc = w as HDC;
                let bg = if msg == WM_CTLCOLOREDIT {
                    0x332d2c
                } else {
                    0x251f1e
                };
                SetTextColor(dc, 0xf7f4f4);
                SetBkColor(dc, bg);
                SetDCBrushColor(dc, bg);
                GetStockObject(DC_BRUSH) as isize
            }
            WM_COMMAND if w as u16 as i32 == IDOK => {
                let read = |id| {
                    let mut buf = [0u16; 2049];
                    let n = GetDlgItemTextW(hwnd, id, buf.as_mut_ptr(), buf.len() as i32);
                    String::from_utf16_lossy(&buf[..n as usize])
                        .trim()
                        .to_owned()
                };
                let name = read(NAME);
                if name.is_empty() {
                    SetFocus(GetDlgItem(hwnd, NAME));
                    return 1;
                }
                let desc = read(DESCRIPTION);
                let fields = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut (String, String);
                if !fields.is_null() {
                    *fields = (name, desc);
                    EndDialog(hwnd, 1);
                }
                1
            }
            WM_COMMAND if w as u16 as i32 == IDCANCEL => {
                EndDialog(hwnd, 0);
                1
            }
            WM_CLOSE => {
                EndDialog(hwnd, 0);
                1
            }
            _ => 0,
        }
    }
}
