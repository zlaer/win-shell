use super::*;
use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::*;

pub(super) struct Layer {
    hwnd: HWND,
    editing: bool,
    last: Option<(Placement, Vec<Reading>, bool)>,
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
impl Layer {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("win-shell widgets"),
                WS_POPUP | WINDOW_STYLE(0x100), // SS_NOTIFY: hit testing while editing
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?
        };
        Ok(Self {
            hwnd,
            last: None,
            editing: false,
        })
    }
    pub fn editable(&mut self, editing: bool) {
        if self.editing == editing {
            return;
        }
        self.editing = editing;
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            let mask = WS_EX_TRANSPARENT.0 as i32;
            SetWindowLongW(
                self.hwnd,
                GWL_EXSTYLE,
                if editing { style & !mask } else { style | mask },
            );
        }
        self.last = None;
    }
    pub fn begin_drag(&self, hwnd: HWND, pt: POINT) -> Option<drag::Drag> {
        if self.hwnd != hwnd || !self.editing {
            return None;
        }
        let (p, rows, _) = self.last.as_ref()?;
        drag::Drag::begin(hwnd, p, rows, pt)
    }
    pub fn update(&mut self, p: &Placement, rows: &[Reading]) {
        unsafe {
            if !visible(p, self.hwnd) {
                if self.last.take().is_some() || IsWindowVisible(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                return;
            }
            let bar = HWND(p.bar as *mut _);
            let before = GetWindow(bar, GW_HWNDPREV).unwrap_or(HWND_TOPMOST);
            let light = light_taskbar();
            if before == self.hwnd
                && self.last.as_ref().is_some_and(|(old, data, was_light)| {
                    old == p && data == rows && *was_light == light
                })
            {
                return;
            }
            if paint(self.hwnd, p, rows, light, self.editing).is_err() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.last = None;
                return;
            }
            if self.last.is_none() || before != self.hwnd {
                // Insert directly above the taskbar, leaving other topmost windows alone.
                let order = if before == self.hwnd {
                    SWP_NOZORDER
                } else {
                    SET_WINDOW_POS_FLAGS(0)
                };
                if SetWindowPos(
                    self.hwnd,
                    before,
                    0,
                    0,
                    0,
                    0,
                    order
                        | SWP_NOACTIVATE
                        | SWP_NOMOVE
                        | SWP_NOSIZE
                        | SWP_SHOWWINDOW
                        | SWP_NOOWNERZORDER,
                )
                .is_err()
                {
                    return;
                }
            }
            self.last = Some((p.clone(), rows.to_vec(), light));
        }
    }
}

unsafe fn visible(p: &Placement, layer: HWND) -> bool {
    let bar = HWND(p.bar as *mut _);
    let mut r = RECT::default();
    if !IsWindowVisible(bar).as_bool() || GetWindowRect(bar, &mut r).is_err() || r != p.rect {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
        return false;
    }
    let m = info.rcMonitor;
    if r.top < m.top || r.bottom > m.bottom || r.left < m.left || r.right > m.right {
        return false;
    }
    let fg = GetForegroundWindow();
    let mut f = RECT::default();
    if fg != bar
        && GetWindowRect(fg, &mut f).is_ok()
        && f.left <= m.left
        && f.right >= m.right
        && f.top <= m.top
        && f.bottom >= m.bottom
    {
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class);
        if !matches!(
            String::from_utf16_lossy(&class[..n as usize]).as_str(),
            "Progman" | "WorkerW"
        ) {
            return false;
        }
    }
    let y = (r.top + r.bottom) / 2;
    [
        p.slot.x,
        p.slot.x + p.slot.width / 2,
        p.slot.x + p.slot.width - 1,
    ]
    .into_iter()
    .all(|x| {
        let root = GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT);
        root == bar || root == layer
    })
}
unsafe fn light_taskbar() -> bool {
    let mut value = 0u32;
    let mut size = 4;
    RegGetValueW(
        HKEY_CURRENT_USER,
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("SystemUsesLightTheme"),
        RRF_RT_REG_DWORD,
        None,
        Some((&mut value as *mut u32).cast()),
        Some(&mut size),
    )
    .is_ok()
        && value != 0
}

fn premultiply(rgb: u32, alpha: u32) -> u32 {
    let channel = |shift: u32| ((rgb >> shift) & 255) * alpha / 255 << shift;
    alpha << 24 | channel(16) | channel(8) | channel(0)
}

// Signed distance to a rounded rectangle, sampled at the pixel centre.
fn badge_alpha(x: f32, y: f32, half_width: f32, half_height: f32, scale: f32) -> u32 {
    let radius = 8.0 * scale;
    let dx = x.abs() - half_width + radius;
    let dy = y.abs() - half_height + radius;
    let distance = (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt() + dx.max(dy).min(0.) - radius;
    let edge = (0.5 - distance).clamp(0., 1.);
    let inside = (0.5 - distance - scale).clamp(0., 1.);
    (edge * 51. - inside * 38.).round() as u32
}

unsafe fn paint(
    hwnd: HWND,
    p: &Placement,
    rows: &[Reading],
    light: bool,
    editing: bool,
) -> Result<()> {
    let width = p.slot.width;
    let height = p.rect.bottom - p.rect.top;
    let size = SIZE {
        cx: width,
        cy: height,
    };
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        let err = windows::core::Error::from_win32();
        let _ = DeleteObject(bmp);
        return Err(err);
    }
    let prev = SelectObject(dc, bmp);
    let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (width * height) as usize);
    pixels.fill(0);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(0xffffff));
    let cell = width / rows.len() as i32;
    let scale = |v: i32| (v * p.dpi / 96).min(height / 2 - 1);
    let split = height / 2 - scale(1);
    for label in [true, false] {
        let px = scale(if label {
            10
        } else if p.slot.compact {
            12
        } else {
            15
        });
        let font = CreateFontW(
            -px,
            0,
            0,
            0,
            if label { 600 } else { 650 },
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            0,
            0,
            ANTIALIASED_QUALITY.0 as u32,
            0,
            w!("Segoe UI Variable Text"),
        );
        let old = SelectObject(dc, font);
        for (i, row) in rows.iter().enumerate() {
            let mut text: Vec<u16> = if label { row.label } else { &row.value }
                .encode_utf16()
                .collect();
            let top = if label { split - scale(15) } else { split };
            let bottom = if label { split } else { split + scale(17) };
            let mut rect = RECT {
                left: i as i32 * cell,
                right: (i as i32 + 1) * cell,
                top,
                bottom,
            };
            DrawTextW(
                dc,
                &mut text,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font);
    }
    let _ = GdiFlush();
    let text = if light { 0x11232a } else { 0xf6fbff };
    let tint = if light { 0x006452 } else { 0x8befd0 };
    let dpi = p.dpi as f32 / 96.;
    let half_width = cell as f32 / 2. - if p.slot.compact { dpi } else { 3. * dpi };
    let half_height = (height as f32 / 2. - dpi).min(20. * dpi);
    for (y, line) in pixels.chunks_exact_mut(width as usize).enumerate() {
        let rgb = if y < split as usize { tint } else { text };
        for (x, pixel) in line.iter_mut().enumerate() {
            let dx = (x % cell as usize) as f32 + 0.5 - cell as f32 / 2.;
            let dy = y as f32 + 0.5 - height as f32 / 2.;
            let alpha = badge_alpha(dx, dy, half_width, half_height, dpi);
            let glyph = *pixel & 255;
            let (base, opacity) = if editing {
                (tint, alpha * 4)
            } else {
                (text, alpha)
            };
            *pixel = premultiply(rgb, glyph) + premultiply(base, opacity * (255 - glyph) / 255);
        }
    }
    let blend = BLENDFUNCTION {
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    };
    let pos = POINT {
        x: p.slot.x,
        y: p.rect.top,
    };
    let result = UpdateLayeredWindow(
        hwnd,
        None,
        Some(&pos),
        Some(&size),
        dc,
        Some(&POINT::default()),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
    SelectObject(dc, prev);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(bmp);
    result
}

#[cfg(test)]
#[test]
fn badge_has_transparent_corners_and_a_thin_outline() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for half in [20., 33.] {
            let alpha = |x: f32, y: f32| {
                badge_alpha(x * scale, y * scale, half * scale, 20. * scale, scale)
            };
            assert_eq!(alpha(0., 0.), 13);
            assert_eq!(alpha(half - 0.5, 0.), 51);
            assert_eq!(alpha(half - 0.5, 19.5), 0);
            assert_eq!(alpha(half + 0.5, 0.), 0);
            assert_eq!(alpha(-half + 0.5, 0.), alpha(half - 0.5, 0.));
        }
    }
}

#[cfg(test)]
impl Layer {
    pub fn shown(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }
    pub fn hit(&self, p: &Placement) -> bool {
        let point = POINT {
            x: p.slot.x + 20,
            y: (p.rect.top + p.rect.bottom) / 2,
        };
        unsafe { WindowFromPoint(point) == self.hwnd }
    }
}
