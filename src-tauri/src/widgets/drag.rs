use super::*;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_ESCAPE, VK_LBUTTON,
};

pub(super) fn sort(rows: &mut [Reading], order: &[String]) {
    rows.sort_by_key(|r| {
        order
            .iter()
            .position(|label| label == r.label)
            .unwrap_or(usize::MAX)
    });
}

pub(super) struct Drag {
    bar: isize,
    start: Slot,
    grab: i32,
    labels: Vec<String>,
}

impl Drag {
    pub fn begin(hwnd: HWND, p: &Placement, rows: &[Reading], point: POINT) -> Option<Self> {
        let grab = point.x - p.slot.x;
        if !(0..p.slot.width).contains(&grab) || rows.is_empty() {
            return None;
        }
        unsafe {
            SetCapture(hwnd);
        }
        Some(Self {
            bar: p.bar,
            start: p.slot,
            grab,
            labels: rows.iter().map(|r| r.label.to_string()).collect(),
        })
    }

    fn preview(&self, p: &Placement, point: POINT, cfg: &mut BarConfig) -> bool {
        if point.y < p.rect.top
            || point.y >= p.rect.bottom
            || point.x < p.rect.left
            || point.x >= p.rect.right
        {
            return false;
        }
        let local = point.x - self.start.x;
        if (local - self.grab).abs() < 4 * p.dpi / 96 {
            return false;
        }
        let count = self.labels.len() as i32;
        if count > 1 && (0..self.start.width).contains(&local) {
            let index = |x: i32| (x * count / self.start.width) as usize;
            let (from, to) = (index(self.grab), index(local));
            if from == to {
                return false;
            }
            let mut labels = self.labels.clone();
            let moved = labels.remove(from);
            labels.insert(to, moved);
            // Keep disabled indicators in their existing slots.
            for label in &labels {
                if !cfg.order.contains(label) {
                    cfg.order.push(label.clone());
                }
            }
            let mut active = labels.iter();
            for label in &mut cfg.order {
                if labels.contains(label) {
                    if let Some(next) = active.next() {
                        label.clone_from(next);
                    }
                }
            }
        } else {
            cfg.right = point.x >= p.rect.left + (p.rect.right - p.rect.left) / 2;
            let x = point.x - self.grab;
            let inset = if cfg.right {
                p.rect.right - x - self.start.width
            } else {
                x - p.rect.left
            };
            cfg.offset = ((inset.max(0) * 96 + p.dpi / 2) / p.dpi) as u32;
            // Do not jump across an occupied region to a different side.
            let mut strict = cfg.clone();
            strict.overflow = Overflow::Compact;
            if slot(p.rect, &p.buttons, p.dpi, count, &strict).is_none() {
                return false;
            }
        }
        true
    }

    pub fn tick(&self, places: &[Placement], rows: &[Reading], layout: &mut BarConfig) -> bool {
        let Some(p) = places.iter().find(|p| p.bar == self.bar) else {
            return false;
        };
        if self.labels.len() != rows.len()
            || !rows
                .iter()
                .all(|row| self.labels.iter().any(|id| id == row.label))
        {
            return false;
        }
        let mut point = POINT::default();
        let held = unsafe {
            if GetCursorPos(&mut point).is_err() || GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 {
                return false;
            }
            GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
        };
        let mut next = layout.clone();
        if self.preview(p, point, &mut next) {
            *layout = next.clone();
            if !held {
                let target = EDITOR.lock().as_mut().map(|(win, cfg)| {
                    *cfg = next.clone();
                    win.clone()
                });
                if let Some(win) = target {
                    let _ = win.emit("widget-layout", next);
                }
            }
        }
        held
    }
}
impl Drop for Drag {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

#[test]
fn reorder_move_and_cancel() {
    let p = Placement {
        bar: 1,
        rect: RECT {
            left: 0,
            right: 1200,
            top: 0,
            bottom: 48,
        },
        slot: Slot {
            x: 10,
            width: 216,
            compact: false,
        },
        dpi: 96,
        buttons: vec![RECT {
            left: 500,
            right: 720,
            top: 0,
            bottom: 48,
        }],
    };
    let mut cfg = BarConfig {
        order: vec!["CPU".into(), "CPU °".into(), "GPU".into(), "RAM".into()],
        ..Default::default()
    };
    let d = Drag {
        bar: 1,
        start: p.slot,
        grab: 36,
        labels: vec!["CPU".into(), "GPU".into(), "RAM".into()],
    };
    assert!(!d.preview(&p, POINT { x: 175, y: 55 }, &mut cfg));
    assert!(d.preview(&p, POINT { x: 175, y: 20 }, &mut cfg));
    assert_eq!(cfg.order, ["GPU", "CPU °", "RAM", "CPU"]);
    assert!(d.preview(&p, POINT { x: 950, y: 24 }, &mut cfg));
    assert!(cfg.right);
    assert_eq!(slot(p.rect, &p.buttons, p.dpi, 3, &cfg).unwrap().x, 914);
    assert!(d.preview(&p, POINT { x: 750, y: 24 }, &mut cfg));
    assert_eq!(slot(p.rect, &p.buttons, p.dpi, 3, &cfg).unwrap().x, 730);
}
