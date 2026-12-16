//! Double-buffered launcher in logical pixels. Controls register hit regions as
//! they draw, so resize, graph pan and zoom use the same layout as the mouse.
use super::*;
use std::os::windows::fs::MetadataExt;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

pub(super) type Area = [i32; 4];
const BG: u32 = 0x16171b;
const SIDE: u32 = 0x1c1d22;
const CARD: u32 = 0x1e1f25;
const EDGE: u32 = 0x34353d;
const FG: u32 = 0xf4f4f7;
const SUB: u32 = 0xa6a7b5;
const ACCENT: u32 = 0xb6a2ff;
const GRID: u32 = 0x131418;
const BUTTON: u32 = 0x27282f;
const HOVER: u32 = 0x393747;
fn rgb(c: u32) -> u32 {
    c.swap_bytes() >> 8
}
fn name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn stat(path: &Path) -> (String, String) {
    let Ok(info) = path.metadata() else {
        return (String::new(), "File not found".into());
    };
    let ticks = info.last_write_time();
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: output buffers are valid, NULL uses the host time zone.
    unsafe {
        FileTimeToSystemTime(&time, &mut utc);
        SystemTimeToTzSpecificLocalTime(null_mut(), &utc, &mut local);
    }
    let date = format!("{:02}/{:02}", local.wMonth, local.wDay);
    let mb = info.len() as f64 / 1048576.;
    let size = if mb >= 1024. {
        format!("{:.2} GB", mb / 1024.)
    } else {
        format!("{mb:.2} MB")
    };
    let detail = format!(
        "{}/{date}  {:02}:{:02}    ·    {size}",
        local.wYear, local.wHour, local.wMinute
    );
    (date, detail)
}

pub(super) struct Surface<'a> {
    dc: HDC,
    w: i32,
    h: i32,
    ui: &'a mut Ui,
}
impl<'a> Surface<'a> {
    pub(super) fn render(
        dc: HDC,
        width: i32,
        height: i32,
        scale: f32,
        page: &Page<'_>,
        ui: &'a mut Ui,
    ) -> io::Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        let w = (width as f32 / scale).ceil() as i32;
        let h = (height as f32 / scale).ceil() as i32;
        let factor = if w as i64 * h as i64 <= 2400000 { 2 } else { 1 };
        // SAFETY: the bitmap is selected into a private DC and deselected
        // before freeing. Restore the mapping before the final downsample.
        unsafe {
            let back = CreateCompatibleDC(dc);
            if back.is_null() {
                return Err(io::Error::last_os_error());
            }
            let bmp = CreateCompatibleBitmap(dc, w * factor, h * factor);
            if bmp.is_null() {
                let err = io::Error::last_os_error();
                DeleteDC(back);
                return Err(err);
            }
            let old = SelectObject(back, bmp);
            let state = SaveDC(back);
            SetMapMode(back, MM_ANISOTROPIC);
            SetWindowExtEx(back, 1, 1, null_mut());
            SetViewportExtEx(back, factor, factor, null_mut());
            SetBkMode(back, TRANSPARENT as i32);
            ui.buttons.clear();
            let mut view = Self { dc: back, w, h, ui };
            match page {
                Page::Launcher(db) => view.draw(db),
                Page::Exit { guest_shutdown, .. } => view.exit_prompt(*guest_shutdown),
            }
            if let Some((_, [x, y, r, b])) =
                view.ui.buttons.iter().find(|a| Some(a.0) == view.ui.focus)
            {
                DrawFocusRect(
                    back,
                    &RECT {
                        left: *x,
                        top: *y,
                        right: x + r,
                        bottom: y + b,
                    },
                );
            }
            RestoreDC(back, state);
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, null_mut());
            StretchBlt(
                dc,
                0,
                0,
                width,
                height,
                back,
                0,
                0,
                w * factor,
                h * factor,
                SRCCOPY,
            );
            SelectObject(back, old);
            DeleteObject(bmp);
            DeleteDC(back);
        }
        Ok(())
    }
    fn panel(&self, [x, y, w, h]: Area, r: i32, fill: u32, line: u32) {
        // SAFETY: brush and pen are deselected before deletion.
        unsafe {
            let brush = CreateSolidBrush(rgb(fill));
            let pen = CreatePen(PS_SOLID, 1, rgb(line));
            let b = SelectObject(self.dc, brush);
            let p = SelectObject(self.dc, pen);
            if r == 0 {
                Rectangle(self.dc, x, y, x + w, y + h);
            } else {
                RoundRect(self.dc, x, y, x + w, y + h, r * 2, r * 2);
            }
            SelectObject(self.dc, p);
            SelectObject(self.dc, b);
            DeleteObject(pen);
            DeleteObject(brush);
        }
    }
    fn dot(&self, x: i32, y: i32, r: i32, fill: u32) {
        self.panel([x - r, y - r, 2 * r, 2 * r], r, fill, fill);
    }
    fn text(&self, area: Area, s: &str, sz: i32, c: u32, center: bool) {
        if s.is_empty() {
            return;
        }
        let [x, y, w, h] = area;
        let mut buf: Vec<_> = s.encode_utf16().collect();
        let mut rect = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        let icon = sz < 0;
        // SAFETY: explicit UTF-16 length, no DT_MODIFYSTRING, font is local.
        unsafe {
            let family = if icon {
                w!("Segoe Fluent Icons")
            } else {
                w!("Segoe UI")
            };
            let weight = if !icon && (sz >= 16 || c == FG || c == ACCENT) {
                600
            } else {
                400
            };
            let font = CreateFontW(
                -sz.abs(),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                ANTIALIASED_QUALITY.into(),
                0,
                family,
            );
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, rgb(c));
            DrawTextW(
                self.dc,
                buf.as_mut_ptr(),
                buf.len() as i32,
                &mut rect,
                DT_SINGLELINE
                    | DT_VCENTER
                    | DT_END_ELLIPSIS
                    | DT_NOPREFIX
                    | if center { DT_CENTER } else { 0 },
            );
            SelectObject(self.dc, old);
            DeleteObject(font);
        }
    }
    fn control(&mut self, a: Action, r: Area) -> bool {
        self.ui.buttons.push((a, r));
        self.ui.hot == Some(a) || self.ui.focus == Some(a)
    }
    fn button(&mut self, a: Action, r: Area, s: &str, sz: i32) {
        let hover = self.control(a, r);
        let (bg, line, fg) = if matches!(a, Start | Save) {
            let color = if hover { 0xcbbcff } else { ACCENT };
            (color, 0xcbbcff, 0x211836)
        } else if hover {
            (HOVER, 0x666380, FG)
        } else {
            (BUTTON, 0x3e4049, FG)
        };
        self.panel(r, 8, bg, line);
        self.text(r, s, sz, fg, true);
    }
    fn exit_prompt(&mut self, guest_shutdown: bool) {
        self.panel([0, 0, self.w, self.h], 0, BG, BG);
        if self.ui.job.is_some() {
            self.text([28, 50, 440, 40], "Saving disk snapshot…", 22, FG, false);
            self.text(
                [28, 96, 440, 28],
                "Large images may take a few minutes. Keep PVMM open.",
                15,
                SUB,
                false,
            );
            return;
        }
        self.text([28, 21, 440, 36], "Save disk changes?", 22, FG, false);
        let detail = if guest_shutdown {
            "The guest has shut down. Only disk changes can be saved."
        } else {
            "The VM was stopped abruptly. Recent writes may be missing."
        };
        self.text([28, 62, 440, 26], detail, 15, SUB, false);
        self.text(
            [28, 88, 440, 26],
            "Restoring a snapshot starts the guest from a cold boot.",
            15,
            SUB,
            false,
        );
        self.button(Discard, [190, 138, 110, 38], "Discard", 15);
        self.button(Save, [312, 138, 156, 38], "Save snapshot", 15);
    }

    fn draw(&mut self, db: &Library) {
        let (w, h) = (self.w, self.h);
        self.panel([0, 0, w, h], 0, BG, BG);
        if self.ui.job.is_some() {
            self.text([0, h / 2 - 40, w, 38], "Writing disk image…", 22, FG, true);
            self.text(
                [0, h / 2, w, 34],
                "Keep PVMM open until the operation finishes.",
                15,
                SUB,
                true,
            );
            return;
        }
        self.panel([0, 0, 236, h], 0, SIDE, EDGE);
        self.text([23, 22, 150, 34], "Virtual machines", 13, SUB, false);
        self.button(Image, [187, 26, 27, 27], "\u{e710}", -13);
        self.ui.rows = ((h - 145) / 53).max(1) as usize;
        self.ui.top = self
            .ui
            .top
            .min(db.images.len().saturating_sub(self.ui.rows));
        for (i, m) in db
            .images
            .iter()
            .enumerate()
            .skip(self.ui.top)
            .take(self.ui.rows)
        {
            let y = 69 + 53 * (i - self.ui.top) as i32;
            let area = [13, y, 209, 48];
            let hot = self.control(Select(i), area);
            if i == db.current {
                self.panel(area, 8, 0x343146, 0x343146);
                self.panel([13, y + 13, 3, 22], 1, ACCENT, ACCENT);
            } else if hot {
                self.panel(area, 8, BUTTON, BUTTON);
            }
            self.dot(38, y + 24, 7, COLORS[m.color]);
            self.text(
                [60, y, 149, 48],
                &name(&m.path),
                15,
                if i == db.current { FG } else { 0xd4d5df },
                false,
            );
        }
        if db.images.len() > self.ui.rows {
            let track = h - 148;
            let count = db.images.len() as i32;
            self.panel(
                [
                    229,
                    69 + track * self.ui.top as i32 / count,
                    3,
                    (track * self.ui.rows as i32 / count).max(5),
                ],
                1,
                0x636473,
                0x636473,
            );
        }
        let Some(m) = db.images.get(db.current) else {
            let cx = (w + 236) / 2;
            let y = h / 2;
            self.text([cx - 200, y - 121, 400, 46], "PVMM", 32, FG, true);
            self.text([cx - 200, y - 75, 400, 30], "Portable VMM", 15, SUB, true);
            let area = [cx - 253, y - 12, 506, 134];
            let hot = self.control(Image, area);
            self.panel(
                area,
                14,
                if hot { HOVER } else { CARD },
                if hot { ACCENT } else { EDGE },
            );
            self.text(
                [cx - 230, y + 11, 460, 44],
                "+    Open image",
                18,
                ACCENT,
                true,
            );
            self.text(
                [cx - 230, y + 56, 460, 34],
                "Drop an ISO or VHDX file here",
                14,
                SUB,
                true,
            );
            return;
        };
        self.panel([16, h - 68, 203, 1], 0, EDGE, EDGE);
        let hot = self.control(Settings, [13, h - 57, 208, 42]);
        if hot {
            self.panel([13, h - 57, 208, 42], 7, BUTTON, BUTTON);
        }
        self.text([24, h - 57, 27, 42], "\u{e713}", -17, SUB, true);
        self.text([60, h - 57, 141, 42], "Settings", 14, FG, false);
        let hot = self.control(Palette, [272, 35, 62, 62]);
        self.dot(303, 66, 30, if hot { HOVER } else { BUTTON });
        self.dot(303, 66, 17, COLORS[m.color]);
        let title = name(&m.path);
        let limit = w - 650;
        let tw = (title
            .chars()
            .map(|c| if c.is_ascii() { 16 } else { 28 })
            .sum::<i32>()
            + 5)
        .min(limit);
        self.text([352, 34, tw, 38], &title, 27, FG, false);
        self.dot(365 + tw, 54, 4, 0x9596a5);
        self.text([376 + tw, 37, 58, 34], "Stopped", 13, SUB, false);
        self.text([352, 74, 17, 23], "\u{eda2}", -14, SUB, true);
        let hot = self.control(Image, [376, 73, w - 625, 27]);
        self.text(
            [376, 73, w - 625, 27],
            &format!(
                "{}   ⌄",
                m.path.file_name().unwrap_or_default().to_string_lossy()
            ),
            14,
            if hot { ACCENT } else { SUB },
            false,
        );
        self.button(Start, [w - 194, 46, 108, 40], "▶   Start", 15);
        self.button(Options, [w - 76, 46, 40, 40], "\u{e712}", -17);
        self.resources(m);
        self.snapshots(m);
        self.text(
            [w - 470, h - 54, 434, 36],
            if db.always_discard {
                "Changes will be discarded automatically on exit"
            } else {
                "Choose whether to save disk changes when the session ends"
            },
            13,
            SUB,
            true,
        );
        if self.ui.boot_key {
            self.text(
                [272, h - 54, 182, 36],
                "Send Space after 2s",
                13,
                ACCENT,
                false,
            );
        }
        if self.ui.palette {
            self.ui.buttons.clear();
            self.panel([269, 102, 229, 103], 12, BUTTON, 0x525360);
            for (i, &c) in COLORS.iter().enumerate() {
                let x = 299 + (i % 5) as i32 * 42;
                let y = 132 + (i / 5) as i32 * 42;
                if self.control(Color(i), [x - 19, y - 19, 38, 38]) || m.color == i {
                    self.dot(x, y, 18, FG);
                    self.dot(x, y, 16, BUTTON);
                }
                self.dot(x, y, 13, c);
                if i == m.color {
                    self.text([x - 11, y - 11, 22, 22], "\u{e73e}", -12, BG, true);
                }
            }
        }
    }

    fn resources(&mut self, m: &Machine) {
        let width = (self.w - 308) / 3;
        self.panel([272, 132, self.w - 308, 115], 12, CARD, EDGE);
        for (i, (glyph, label)) in [
            ("\u{e950}", "CPU"),
            ("\u{e977}", "Memory"),
            ("\u{e774}", "Network"),
        ]
        .iter()
        .enumerate()
        {
            let x = 296 + i as i32 * width;
            if i > 0 {
                self.panel([x - 24, 158, 1, 64], 0, EDGE, EDGE);
            }
            self.text([x, 150, 19, 29], glyph, -16, SUB, true);
            self.text([x + 27, 150, width - 60, 29], label, 14, 0xcacbd5, false);
            if i < 2 {
                let (value, minus, plus) = if i == 0 {
                    (
                        format!("{} core{}", m.cpu, if m.cpu == 1 { "" } else { "s" }),
                        CpuDown,
                        CpuUp,
                    )
                } else if m.ram == 512 {
                    ("512 MB".into(), RamDown, RamUp)
                } else {
                    (format!("{} GB", m.ram / 1024), RamDown, RamUp)
                };
                self.text([x, 187, width - 121, 36], &value, 18, FG, false);
                let left = x + width - 116;
                self.panel([left, 191, 68, 29], 6, BUTTON, 0x41424a);
                self.panel([left + 34, 197, 1, 17], 0, 0x464751, 0x464751);
                for (j, a) in [minus, plus].iter().enumerate() {
                    let r = [left + 34 * j as i32, 191, 34, 29];
                    let hot = self.control(*a, r);
                    self.text(
                        r,
                        if j == 0 { "\u{e921}" } else { "\u{e710}" },
                        -12,
                        if hot { ACCENT } else { FG },
                        true,
                    );
                }
            } else {
                let on = self.ui.network;
                let hot = self.control(Network, [x - 10, 148, width - 29, 85]);
                self.text(
                    [x, 187, 85, 36],
                    if on { "On" } else { "Off" },
                    16,
                    if on { ACCENT } else { FG },
                    false,
                );
                let sx = x + width - 88;
                self.panel(
                    [sx, 194, 40, 22],
                    11,
                    if on { ACCENT } else { 0x393a42 },
                    if hot { FG } else { 0x686977 },
                );
                self.dot(
                    sx + if on { 29 } else { 11 },
                    205,
                    7,
                    if on { BG } else { 0xd9dae4 },
                );
            }
        }
    }
    fn edge(&self, a: (i32, i32), b: (i32, i32), color: u32) {
        let mid = (a.0 + b.0) / 2;
        let points = [a, (mid, a.1), (mid, b.1), b].map(|(x, y)| POINT { x, y });
        // SAFETY: four points form a cubic curve in the clipped graph.
        unsafe {
            let pen = CreatePen(PS_SOLID, 2, rgb(color));
            let old = SelectObject(self.dc, pen);
            PolyBezier(self.dc, points.as_ptr(), 4);
            SelectObject(self.dc, old);
            DeleteObject(pen);
        }
    }
    fn snapshots(&mut self, m: &Machine) {
        let w = self.w;
        let gh = self.h - 472;
        let gw = w - 308;
        self.edge((276, 296), (291, 301), ACCENT);
        self.edge((276, 296), (291, 291), ACCENT);
        for (x, y) in [(276, 296), (291, 301), (291, 291)] {
            self.dot(x, y, 3, ACCENT);
            self.dot(x, y, 1, BG);
        }
        self.text([302, 278, 246, 36], "Snapshots", 18, FG, false);
        self.button(Restore, [w - 172, 278, 136, 36], "Open snapshot", 14);
        let graph = [272, 329, gw, gh];
        self.ui.graph = graph;
        self.panel([272, 329, gw, gh + 79], 12, CARD, EDGE);
        self.panel(graph, 12, GRID, EDGE);
        self.panel([273, 329 + gh - 12, gw - 2, 12], 0, GRID, GRID);
        self.panel([273, 329 + gh, gw - 2, 1], 0, EDGE, EDGE);
        // SAFETY: confine all graph operations to the scrollable viewport.
        let saved = unsafe {
            let id = SaveDC(self.dc);
            IntersectClipRect(self.dc, 274, 332, w - 38, 329 + gh - 1);
            id
        };
        for x in (282..w - 41).step_by(17) {
            for y in (339..gh + 324).step_by(17) {
                // SAFETY: the selected DC is live and clipped.
                unsafe {
                    SetPixelV(self.dc, x, y, rgb(0x4e4e60));
                }
            }
        }
        let layout = m.layout();
        let depth = layout.iter().map(|p| p.0).max().unwrap() as i32;
        let rows = layout.iter().map(|p| p.1).max().unwrap() as i32;
        let step = ((gw - 180) / 3).clamp(155, 220);
        let rise = ((gh - 144) / 2).clamp(48, 80);
        if self.ui.zoom == 0 {
            self.ui.zoom = ((gw - 155) * 100 / (depth * step).max(1))
                .min((gh - 99) * 100 / (rows * rise).max(1))
                .clamp(40, 100);
        }
        let z = self.ui.zoom;
        let dx = step * z / 100;
        let dy = rise * z / 100;
        let padx = (depth * dx - gw + 180).max(0);
        let pady = (rows * dy - gh + 144).max(0);
        self.ui.pan.0 = self.ui.pan.0.clamp(-padx / 2 - 40, padx / 2 + 40);
        self.ui.pan.1 = self.ui.pan.1.clamp(-pady / 2 - 40, pady / 2 + 40);
        let pos = |id: usize| {
            let (col, row) = layout[id];
            (
                272 + (gw - depth * dx) / 2 + col as i32 * dx + self.ui.pan.0,
                329 + (gh - rows * dy) / 2 - 18 + row as i32 * dy + self.ui.pan.1,
            )
        };
        let coords: Vec<_> = (0..layout.len()).map(pos).collect();
        let mut active = vec![false; coords.len()];
        let mut id = self.ui.node;
        while id != 0 {
            active[id] = true;
            id = m.snapshots[id - 1].parent;
        }
        active[0] = true;
        for (i, s) in m.snapshots.iter().enumerate() {
            self.edge(
                coords[s.parent],
                coords[i + 1],
                if active[i + 1] { ACCENT } else { 0x656879 },
            );
        }
        for (i, &(x, y)) in coords.iter().enumerate() {
            if x < 225 || x > w + 14 || y < 299 || y > gh + 350 {
                continue;
            }
            let current = i == self.ui.node;
            let tone = if active[i] { ACCENT } else { 0x797c90 };
            let radius = (z / 10).clamp(6, 14);
            let label = (dx - 12).clamp(52, 190);
            let hot = if x > 272 && x < w - 36 && y > 329 && y < 329 + gh {
                let left = (x - label / 2).max(273);
                let top = (y - radius - 5).max(330);
                self.control(
                    SelectNode(i),
                    [
                        left,
                        top,
                        (x + label / 2).min(w - 37) - left,
                        (y + dy).min(gh + 329) - top,
                    ],
                )
            } else {
                false
            };
            self.dot(x, y, radius + 5, GRID);
            if current || hot {
                self.dot(x, y, radius + 5, tone);
                self.dot(x, y, radius + 4, 0x272334);
            }
            self.dot(x, y, radius, tone);
            if current {
                self.text(
                    [x - radius, y - radius, radius * 2, radius * 2],
                    "\u{e73e}",
                    -radius - 2,
                    BG,
                    true,
                );
            } else {
                self.dot(x, y, radius - 2, GRID);
                self.dot(x, y, radius / 3, tone);
            }
            let title = m.title(i);
            if m.default_node == i {
                self.text(
                    [x - 42, y - radius - 27, 84, 20],
                    "Default",
                    12,
                    ACCENT,
                    true,
                );
            }
            self.text(
                [x - label / 2, y + radius + 5, label, 22],
                &title,
                if z < 70 { 11 } else { 14 },
                if current { ACCENT } else { 0xd4d5df },
                true,
            );
            if z >= 80 {
                self.text(
                    [x - 41, y + radius + 26, 82, 18],
                    &stat(m.disk(i)).0,
                    12,
                    SUB,
                    true,
                );
            }
        }
        // SAFETY: restore the caller's clip and mapping.
        unsafe {
            RestoreDC(self.dc, saved);
        }
        let y = gh + 283;
        self.panel([288, y, 140, 31], 7, CARD, EDGE);
        for (x, a, g) in [
            (288, ZoomOut, "\u{e921}"),
            (359, ZoomIn, "\u{e710}"),
            (394, Fit, "\u{e740}"),
        ] {
            let r = [x, y, 34, 31];
            let hover = self.control(a, r);
            self.text(r, g, -12, if hover { ACCENT } else { FG }, true);
        }
        self.text([319, y, 43, 31], &format!("{z}%"), 12, FG, true);
        self.panel([392, y + 8, 1, 15], 0, EDGE, EDGE);
        let disk = m.disk(self.ui.node);
        let footer = 329 + gh;
        self.panel([292, footer + 21, 36, 36], 9, 0x312d42, 0x312d42);
        self.text([292, footer + 21, 36, 36], "\u{e8b7}", -17, ACCENT, true);
        let label = m.title(self.ui.node);
        let description = if self.ui.node == 0 {
            ""
        } else {
            &m.snapshots[self.ui.node - 1].description
        };
        self.text([341, footer + 13, w - 600, 26], &label, 15, FG, false);
        self.text(
            [341, footer + 39, w - 600, 24],
            &if description.is_empty() {
                stat(disk).1
            } else {
                format!(
                    "{}   ·   {}",
                    description.replace(['\r', '\n'], " "),
                    stat(disk).1
                )
            },
            13,
            SUB,
            false,
        );
        if self.ui.node > 0 {
            self.button(
                Start,
                [w - 245, footer + 21, 146, 36],
                "Restore and start",
                14,
            );
        }
        self.button(SnapshotMenu, [w - 87, footer + 21, 35, 36], "\u{e712}", -15);
    }
}
