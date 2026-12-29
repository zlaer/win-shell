//! Тень вне границ WebView. Прозрачная середина сохраняет системный Acrylic.
use parking_lot::Mutex;
use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowRect, IsWindowVisible, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};

// Соответствует corner-shape: superellipse(log2(3)) в launcher.css.
pub const FROST_RADIUS: u8 = 36;

#[derive(Default)]
pub struct LauncherShadow(Mutex<Layer>);

#[derive(Default)]
struct Layer {
    hwnd: usize,
    cached: Option<Shape>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    width: i32,
    height: i32,
    dpi: u32,
    strength: u8,
    radius: u8,
}

impl LauncherShadow {
    pub fn show(&self, launcher: HWND, strength: u8, radius: u8) {
        if strength == 0 {
            self.hide();
            return;
        }
        let mut layer = self.0.lock();
        if let Err(err) = unsafe { layer.show(launcher, strength.min(100), radius) } {
            layer.hide();
            log::warn!("Не удалось показать тень лаунчера: {err}");
        }
    }

    pub fn hide(&self) {
        self.0.lock().hide();
    }

    pub fn visible_strength(&self) -> u8 {
        let layer = self.0.lock();
        if layer.hwnd != 0 && unsafe { IsWindowVisible(layer.handle()).as_bool() } {
            layer.cached.map_or(0, |shape| shape.strength)
        } else {
            0
        }
    }

    pub fn destroy(&self) {
        let mut layer = self.0.lock();
        if layer.hwnd != 0 {
            unsafe {
                let _ = DestroyWindow(layer.handle());
            }
            *layer = Layer::default();
        }
    }
}

impl Layer {
    fn handle(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn hide(&self) {
        if self.hwnd != 0 && unsafe { IsWindowVisible(self.handle()).as_bool() } {
            unsafe {
                let _ = ShowWindow(self.handle(), SW_HIDE);
            }
            crate::windowing::clear_topmost(self.handle());
        }
    }

    unsafe fn show(&mut self, launcher: HWND, strength: u8, radius: u8) -> Result<()> {
        let mut rect = RECT::default();
        GetWindowRect(launcher, &mut rect)?;
        let shape = Shape {
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            dpi: GetDpiForWindow(launcher).max(96),
            strength,
            radius,
        };
        if self.hwnd == 0 {
            // Слой пропускает мышь, не активируется и не попадает в Alt+Tab.
            self.hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?
            .0 as usize;
        }
        if self.cached != Some(shape) {
            shape.upload(self.handle())?;
            self.cached = Some(shape);
        }
        let pad = shape.padding();
        SetWindowPos(
            self.handle(),
            launcher,
            rect.left - pad,
            rect.top - pad,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
        )
    }
}

impl Shape {
    fn padding(self) -> i32 {
        (self.dpi * 36).div_ceil(96) as i32
    }

    // Расстояние до скруглённого прямоугольника. Снизу тень немного длиннее.
    fn alpha(self, x: i32, y: i32) -> u8 {
        let scale = self.dpi as f32 / 96.0;
        // Считаем расстояние от центра физического пикселя до контура панели.
        let dx = ((-x - 1).max(x - self.width) as f32 + 0.5) / scale;
        let dy = ((-y - 1).max(y - self.height) as f32 + 0.5) / scale;
        let radius = f32::from(self.radius);
        if dx < 0.0 && dy < 0.0 && (dx < -radius || dy < -radius) {
            return 0;
        }
        let u = (dx + radius).max(0.0);
        let v = (dy + radius).max(0.0);
        let distance = if self.radius == FROST_RADIUS && u > 0.0 && v > 0.0 {
            // Нормируем расстояние по градиенту, чтобы толщина сглаживания
            // оставалась равной одному пикселю по всей дуге.
            let norm = (u * u * u + v * v * v).cbrt();
            (norm - radius) * norm * norm / (u * u).hypot(v * v)
        } else {
            u.hypot(v) - radius
        };
        let coverage = (distance * scale + 0.5).clamp(0.0, 1.0);
        if coverage == 0.0 {
            return 0;
        }
        let distance = distance.max(0.0);
        let vertical = (dy + radius).max(0.0) / (distance + radius);
        let reach = 28.0 + if y >= self.height / 2 { 8.0 } else { -8.0 } * vertical;
        let fade = (1.0 - distance / reach).max(0.0);
        (210.0 * coverage * fade * fade) as u8
    }

    // UpdateLayeredWindow сохраняет изображение. При повторном показе достаточно
    // переместить слой, пока размер, DPI и сила тени не изменятся.
    unsafe fn upload(self, hwnd: HWND) -> Result<()> {
        let pad = self.padding();
        let size = SIZE {
            cx: self.width + 2 * pad,
            cy: self.height + 2 * pad,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            let err = windows::core::Error::from_win32();
            let _ = DeleteObject(bitmap);
            return Err(err);
        }
        let pixels =
            std::slice::from_raw_parts_mut(bits.cast::<u32>(), size.cx as usize * size.cy as usize);
        for (y, row) in pixels.chunks_exact_mut(size.cx as usize).enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = (self.alpha(x as i32 - pad, y as i32 - pad) as u32) << 24;
            }
        }
        let blend = BLENDFUNCTION {
            SourceConstantAlpha: (self.strength as u16 * 255 / 100) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let prev = SelectObject(dc, bitmap);
        let result = UpdateLayeredWindow(
            hwnd,
            None,
            None,
            Some(&size),
            dc,
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = SelectObject(dc, prev);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap);
        result
    }
}

#[test]
fn shadow_fades_outside_and_keeps_acrylic_clear() {
    let shape = Shape {
        width: 420,
        height: 360,
        dpi: 96,
        strength: 35,
        radius: 8,
    };
    assert_eq!(shape.alpha(210, 180), 0);
    assert_eq!(shape.alpha(0, 100), 0);
    assert!(shape.alpha(-1, 100) > shape.alpha(-12, 100));
    assert!(shape.alpha(-12, 100) > 0);
    assert_eq!(shape.alpha(-shape.padding(), 100), 0);
    assert_eq!(shape.alpha(210, 360 + shape.padding() - 1), 0);
    let scaled = Shape { dpi: 192, ..shape };
    assert!(scaled.alpha(-23, 100).abs_diff(shape.alpha(-12, 100)) <= 3);
    let frost = Shape {
        radius: FROST_RADIUS,
        ..shape
    };
    assert!(frost.alpha(4, 4) > 0);
    assert!(frost.alpha(6, 7) > frost.alpha(7, 7));
    assert!(frost.alpha(7, 7) > frost.alpha(8, 7));
    assert!(frost.alpha(21, 0) > 0);
    assert_eq!(frost.alpha(35, 0), 0);
    assert_eq!(frost.alpha(4, 4), frost.alpha(415, 4));
    assert_eq!(shape.alpha(4, 4), 0);
    assert_eq!(frost.alpha(10, 10), 0);
}
