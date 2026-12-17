//! End-to-end Per-Monitor DPI V2 and physical/logical monitor coordinate helpers.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    GetThreadDpiAwarenessContext, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
    SetThreadDpiAwarenessContext,
};
use windows::core::BOOL;

const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

/// Logical device-independent pixel value (`1 DIP = 1/96 inch`).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct LogicalDip(pub f32);

/// Physical raster/screen pixel value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysicalPx(pub i32);

impl LogicalDip {
    /// Converts logical DIPs to rounded physical pixels using `scale` (`dpi / 96.0`).
    #[inline]
    pub fn to_phys(self, scale: f32) -> PhysicalPx {
        if !self.0.is_finite() {
            return PhysicalPx(0);
        }
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        PhysicalPx((self.0 * s).round() as i32)
    }
}

/// Extracts signed 16-bit screen/client coordinates `(x, y)` from a Win32 `LPARAM`
/// (`GET_X_LPARAM` / `GET_Y_LPARAM` equivalent) with proper sign extension so negative
/// virtual-desktop coordinates (e.g. a left secondary display at `x = -1920`) never wrap to
/// unsigned `~63616`.
#[inline]
pub const fn unpack_signed_lparam_xy(lparam: isize) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// Signed `i32` clamping helper that never panics even when `min > max` (returns `min`).
#[inline]
pub const fn clamp_i32_safe(value: i32, min: i32, max: i32) -> i32 {
    if min >= max || value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// Finite `f32` clamping helper that never panics even when `min > max` or `value` is `NaN`.
#[inline]
pub fn clamp_f32_safe(value: f32, min: f32, max: f32) -> f32 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    if min >= max || !value.is_finite() {
        return min;
    }
    value.clamp(min, max)
}

impl PhysicalPx {
    /// Converts physical pixels to logical DIPs using `scale` (`dpi / 96.0`).
    #[inline]
    pub fn to_dip(self, scale: f32) -> LogicalDip {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        LogicalDip(self.0 as f32 / s)
    }
}

/// Physical and logical geometry metrics for a display monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMetrics {
    pub origin_phys: (i32, i32),
    pub size_phys: (i32, i32),
    /// Operating-system work-area rectangle `(left, top, right, bottom)` in physical pixels
    /// (`rcWork`, deducting top MenuBar only).
    pub work_rect_px: (i32, i32, i32, i32),
    pub size_dip: (f32, f32),
    pub dpi: u32,
    pub scale: f32,
}

impl MonitorMetrics {
    /// Constructs [`MonitorMetrics`] from raw physical `rcMonitor` bounds and effective DPI.
    /// Defaults [`Self::work_rect_px`] to the full monitor bounds until [`Self::with_work_rect`]
    /// supplies `MONITORINFO::rcWork`.
    pub fn from_raw(left: i32, top: i32, right: i32, bottom: i32, dpi: u32) -> Self {
        let w = right.saturating_sub(left).max(1);
        let h = bottom.saturating_sub(top).max(1);
        let clean_dpi = if dpi == 0 { 96 } else { dpi };
        let scale = (clean_dpi as f32 / 96.0).max(1.0);
        Self {
            origin_phys: (left, top),
            size_phys: (w, h),
            work_rect_px: (left, top, left.saturating_add(w), top.saturating_add(h)),
            size_dip: (w as f32 / scale, h as f32 / scale),
            dpi: clean_dpi,
            scale,
        }
    }

    /// Supplies explicit OS work-area physical bounds (`rcWork`).
    #[inline]
    pub const fn with_work_rect(mut self, left: i32, top: i32, right: i32, bottom: i32) -> Self {
        self.work_rect_px = (left, top, right, bottom);
        self
    }

    /// Returns the OS work-area physical rectangle `(left, top, right, bottom)`.
    #[inline]
    pub const fn work_rect(self) -> (i32, i32, i32, i32) {
        self.work_rect_px
    }

    /// Returns the physical bounding rectangle `(left, top, right, bottom)` of this monitor.
    #[inline]
    pub fn monitor_rect_px(&self) -> (i32, i32, i32, i32) {
        (
            self.origin_phys.0,
            self.origin_phys.1,
            self.origin_phys.0.saturating_add(self.size_phys.0),
            self.origin_phys.1.saturating_add(self.size_phys.1),
        )
    }

    /// Returns `true` when physical screen coordinate `(x, y)` lies inside this monitor.
    #[inline]
    pub fn contains_point_phys(&self, x: i32, y: i32) -> bool {
        let (l, t, r, b) = self.monitor_rect_px();
        x >= l && x < r && y >= t && y < b
    }

    /// Converts global virtual-desktop physical coordinates `(x, y)` into monitor-local
    /// physical coordinates relative to `origin_phys` (preserving sign cleanly for negative X/Y).
    #[inline]
    pub const fn screen_to_local_phys(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x.saturating_sub(self.origin_phys.0),
            y.saturating_sub(self.origin_phys.1),
        )
    }

    /// Converts monitor-local physical coordinates `(lx, ly)` back into virtual-desktop screen
    /// coordinates.
    #[inline]
    pub const fn local_to_screen_phys(&self, lx: i32, ly: i32) -> (i32, i32) {
        (
            self.origin_phys.0.saturating_add(lx),
            self.origin_phys.1.saturating_add(ly),
        )
    }

    /// Clamps physical virtual-desktop point `(x, y)` safely inside `[left, right - 1] x [top, bottom - 1]`.
    #[inline]
    pub fn clamp_point_phys(&self, x: i32, y: i32) -> (i32, i32) {
        let (l, t, r, b) = self.monitor_rect_px();
        (
            clamp_i32_safe(x, l, r.saturating_sub(1)),
            clamp_i32_safe(y, t, b.saturating_sub(1)),
        )
    }
}

/// Descriptor of an attached physical display monitor combining its stable Win32 `HMONITOR`
/// handle, effective per-monitor [`MonitorMetrics`], and primary-display flag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayDescriptor {
    pub hmonitor: isize,
    pub metrics: MonitorMetrics,
    pub is_primary: bool,
}

impl DisplayDescriptor {
    /// Pure constructor building a [`DisplayDescriptor`] from raw physical `rcMonitor` bounds,
    /// effective DPI, and primary flag.
    pub fn from_raw(
        hmonitor: isize,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        dpi: u32,
        is_primary: bool,
    ) -> Self {
        Self {
            hmonitor,
            metrics: MonitorMetrics::from_raw(left, top, right, bottom, dpi),
            is_primary,
        }
    }

    /// Returns the OS work-area physical rectangle `(left, top, right, bottom)` for this display.
    #[inline]
    pub const fn work_rect_px(self) -> (i32, i32, i32, i32) {
        self.metrics.work_rect_px
    }

    /// Sorts display descriptors deterministically: primary monitor first, then left-to-right by
    /// physical X origin, top-to-bottom by physical Y origin, and finally by `hmonitor` handle.
    pub fn sort_descriptors(descriptors: &mut [DisplayDescriptor]) {
        descriptors.sort_by(|a, b| {
            b.is_primary
                .cmp(&a.is_primary)
                .then_with(|| a.metrics.origin_phys.0.cmp(&b.metrics.origin_phys.0))
                .then_with(|| a.metrics.origin_phys.1.cmp(&b.metrics.origin_phys.1))
                .then_with(|| a.hmonitor.cmp(&b.hmonitor))
        });
    }
}

/// Returns `true` when the calling thread's current Win32 DPI awareness context is
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
#[inline]
pub fn is_current_thread_per_monitor_dpi_v2() -> bool {
    unsafe {
        let current = GetThreadDpiAwarenessContext();
        AreDpiAwarenessContextsEqual(current, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool()
    }
}

/// RAII thread-local DPI awareness guard that switches the current thread into
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` on entry and restores the thread's previous
/// `DPI_AWARENESS_CONTEXT` on drop (including across panic unwinds and nested scopes).
///
/// Use around every Win32 monitor enumeration, `GetMonitorInfoW`, `SPI_SETWORKAREA`, and
/// coordinate/DPI query on worker or UI threads so Windows never virtualizes secondary-monitor
/// coordinates by the primary display's DPI scale.
#[derive(Debug)]
pub struct ThreadDpiAwarenessGuard {
    previous: Option<DPI_AWARENESS_CONTEXT>,
    /// Thread-local context handle must be dropped on the same thread that entered it (`!Send`, `!Sync`).
    _not_send_sync: PhantomData<*mut ()>,
}

impl ThreadDpiAwarenessGuard {
    /// Switches the calling thread to `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, saving the
    /// prior thread context to be restored automatically on [`Drop`].
    #[must_use = "dropping ThreadDpiAwarenessGuard immediately restores the previous DPI context"]
    #[inline]
    pub fn enter_per_monitor_v2() -> Self {
        let prev =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let previous = (!prev.0.is_null()).then_some(prev);
        Self {
            previous,
            _not_send_sync: PhantomData,
        }
    }

    /// Returns `true` when `SetThreadDpiAwarenessContext` succeeded and saved a valid previous
    /// context handle to restore on drop.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.previous.is_some()
    }
}

impl Drop for ThreadDpiAwarenessGuard {
    #[inline]
    fn drop(&mut self) {
        if let Some(prev) = self.previous.take() {
            let _ = unsafe { SetThreadDpiAwarenessContext(prev) };
        }
    }
}

/// Executes `f` while the calling thread is guaranteed to run under
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`, restoring the prior thread DPI context on return
/// or unwind.
#[inline]
pub fn with_per_monitor_dpi_awareness_v2<R>(f: impl FnOnce() -> R) -> R {
    let _guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    f()
}

/// Enumerates all currently attached physical displays via `EnumDisplayMonitors`,
/// `GetMonitorInfoW`, and `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` under a thread-scoped
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` guard so physical coordinates are never
/// DPI-virtualized on helper threads.
///
/// Queries the live effective Per-Monitor V2 DPI for `hmonitor`, returning `None` if `hmonitor`
/// is zero or the OS query fails.
pub(crate) fn query_live_monitor_dpi(hmonitor: isize) -> Option<u32> {
    if hmonitor == 0 {
        return None;
    }
    let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    let ok = unsafe {
        GetDpiForMonitor(
            HMONITOR(hmonitor as *mut c_void),
            MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        )
    }
    .is_ok();
    (ok && dpi_x > 0).then_some(dpi_x)
}

/// The returned list is deterministically sorted with the primary monitor first, followed by
/// secondary displays ordered spatially (`origin_phys.0`, `origin_phys.1`, `hmonitor`).
pub fn enumerate_all_monitor_metrics() -> Vec<DisplayDescriptor> {
    let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    unsafe extern "system" fn enum_monitor_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        if hmon.is_invalid() || lparam.0 == 0 {
            return BOOL(1);
        }
        let out = unsafe { &mut *(lparam.0 as *mut Vec<DisplayDescriptor>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(hmon, &mut info).as_bool() } {
            return BOOL(1);
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
            .is_ok()
            && dpi_x > 0
        {
            dpi_x
        } else {
            96
        };
        let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;
        let mut desc = DisplayDescriptor::from_raw(
            hmon.0 as isize,
            info.rcMonitor.left,
            info.rcMonitor.top,
            info.rcMonitor.right,
            info.rcMonitor.bottom,
            dpi,
            is_primary,
        );
        desc.metrics = desc.metrics.with_work_rect(
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        );
        out.push(desc);
        BOOL(1)
    }

    let mut descriptors: Vec<DisplayDescriptor> = Vec::with_capacity(4);
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut descriptors as *mut Vec<DisplayDescriptor> as isize),
        );
    }

    if descriptors.is_empty() {
        let primary_hmon =
            unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let hmon_raw = if primary_hmon.is_invalid() {
            1isize
        } else {
            primary_hmon.0 as isize
        };
        descriptors.push(DisplayDescriptor {
            hmonitor: hmon_raw,
            metrics: query_primary_monitor_metrics(),
            is_primary: true,
        });
    } else {
        DisplayDescriptor::sort_descriptors(&mut descriptors);
    }

    descriptors
}

/// Enables process-wide `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
///
/// Must be called on the very first line of `main()` before any Win32 / winit / Rune window
/// creation or monitor query. Returns `true` if Windows accepted the context, if an embedded
/// manifest or prior call already locked process DPI awareness (`ERROR_ACCESS_DENIED`), or if the
/// active thread/process context is already `PER_MONITOR_AWARE_V2`.
pub fn enable_process_per_monitor_dpi_v2() -> bool {
    let ok = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok()
    };
    if ok {
        true
    } else {
        // When the application manifest or a previous call already specifies PerMonitorV2,
        // Windows returns FALSE / ERROR_ACCESS_DENIED (0x80070005).
        windows::core::Error::from_thread().code().0 as u32 == 0x8007_0005
            || is_current_thread_per_monitor_dpi_v2()
    }
}

/// Backward-compatible alias for [`enable_process_per_monitor_dpi_v2`].
#[inline]
pub fn enable_per_monitor_dpi_v2() -> bool {
    enable_process_per_monitor_dpi_v2()
}

/// Queries live [`MonitorMetrics`] for `hwnd` using `GetDpiForWindow` and `MonitorFromWindow`
/// under a thread-scoped `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` guard.
pub fn query_monitor_metrics_for_hwnd(hwnd: isize) -> MonitorMetrics {
    let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let hwnd_win = HWND(hwnd as *mut c_void);
    if hwnd == 0 || hwnd_win.0.is_null() {
        return query_primary_monitor_metrics();
    }

    let monitor = unsafe { MonitorFromWindow(hwnd_win, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let has_info = !monitor.is_invalid() && unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() };
    if !has_info {
        return query_primary_monitor_metrics();
    }

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x > 0
    {
        dpi_x
    } else {
        let win_dpi = unsafe { GetDpiForWindow(hwnd_win) };
        if win_dpi != 0 { win_dpi } else { 96 }
    };

    MonitorMetrics::from_raw(
        info.rcMonitor.left,
        info.rcMonitor.top,
        info.rcMonitor.right,
        info.rcMonitor.bottom,
        dpi,
    )
    .with_work_rect(
        info.rcWork.left,
        info.rcWork.top,
        info.rcWork.right,
        info.rcWork.bottom,
    )
}

/// Queries live [`MonitorMetrics`] for the primary desktop monitor (`MonitorFromPoint((0, 0))`)
/// under a thread-scoped `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` guard.
pub fn query_primary_monitor_metrics() -> MonitorMetrics {
    let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !monitor.is_invalid() && unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
            .is_ok()
            && dpi_x > 0
        {
            dpi_x
        } else {
            96
        };
        MonitorMetrics::from_raw(
            info.rcMonitor.left,
            info.rcMonitor.top,
            info.rcMonitor.right,
            info.rcMonitor.bottom,
            dpi,
        )
        .with_work_rect(
            info.rcWork.left,
            info.rcWork.top,
            info.rcWork.right,
            info.rcWork.bottom,
        )
    } else {
        MonitorMetrics::from_raw(0, 0, 1920, 1080, 96)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_physical_roundtrip_scales() {
        let h_dip = LogicalDip(28.0);
        assert_eq!(h_dip.to_phys(1.0), PhysicalPx(28));
        assert_eq!(h_dip.to_phys(1.25), PhysicalPx(35));
        assert_eq!(h_dip.to_phys(1.5), PhysicalPx(42));
        assert_eq!(h_dip.to_phys(2.0), PhysicalPx(56));

        let m = MonitorMetrics::from_raw(0, 0, 2560, 1440, 120);
        assert!((m.scale - 1.25).abs() < 1e-4);
        assert_eq!(m.size_phys, (2560, 1440));
        assert!((m.size_dip.0 - 2048.0).abs() < 1e-2);
        assert!((m.size_dip.1 - 1152.0).abs() < 1e-2);
    }

    #[test]
    fn mixed_dpi_multi_monitor_descriptors_sort_and_compute_independent_coords() {
        let sec_right = DisplayDescriptor::from_raw(0x300, 2560, 0, 6400, 2160, 192, false);
        let sec_left = DisplayDescriptor::from_raw(0x200, -1920, 180, 0, 1260, 96, false);
        let primary = DisplayDescriptor::from_raw(0x100, 0, 0, 2560, 1440, 144, true);

        let mut list = vec![sec_right, sec_left, primary];
        DisplayDescriptor::sort_descriptors(&mut list);

        // Primary always sorts first, then secondary displays spatially left-to-right.
        assert_eq!(list[0].hmonitor, 0x100);
        assert!(list[0].is_primary);
        assert_eq!(list[1].hmonitor, 0x200);
        assert!(!list[1].is_primary);
        assert_eq!(list[2].hmonitor, 0x300);
        assert!(!list[2].is_primary);

        // Mixed DPI independent logical DIP calculations & negative coordinate hit checks.
        assert!((list[0].metrics.scale - 1.5).abs() < 1e-4);
        assert!((list[0].metrics.size_dip.0 - 1706.6667).abs() < 0.1);
        assert!((list[1].metrics.scale - 1.0).abs() < 1e-4);
        assert_eq!(list[1].metrics.origin_phys, (-1920, 180));
        assert_eq!(list[1].metrics.size_phys, (1920, 1080));
        assert!((list[1].metrics.size_dip.0 - 1920.0).abs() < 1e-2);
        assert!((list[2].metrics.scale - 2.0).abs() < 1e-4);
        assert!((list[2].metrics.size_dip.0 - 1920.0).abs() < 1e-2);
        assert!((list[2].metrics.size_dip.1 - 1080.0).abs() < 1e-2);

        assert!(list[1].metrics.contains_point_phys(-100, 500));
        assert!(!list[1].metrics.contains_point_phys(100, 500));
        assert!(list[0].metrics.contains_point_phys(100, 500));
        assert!(list[2].metrics.contains_point_phys(3000, 500));
    }

    #[test]
    fn enumerate_all_monitor_metrics_returns_primary_first_with_valid_dpi() {
        let displays = enumerate_all_monitor_metrics();
        assert!(!displays.is_empty(), "at least one display must be enumerated");
        assert!(displays[0].is_primary, "primary display must sort first");
        for d in &displays {
            assert_ne!(d.hmonitor, 0);
            assert!(d.metrics.dpi >= 96);
            assert!(d.metrics.scale >= 1.0);
            assert!(d.metrics.size_phys.0 > 0 && d.metrics.size_phys.1 > 0);
            assert!(d.metrics.size_dip.0 > 0.0 && d.metrics.size_dip.1 > 0.0);
        }
    }

    #[test]
    fn thread_dpi_awareness_guard_switches_to_pmv2_and_restores_on_drop_and_unwind() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, DPI_AWARENESS_CONTEXT_UNAWARE,
        };

        // Run on a dedicated worker thread so mutating the thread DPI context never interferes
        // with other tests executing concurrently on the test runner threads.
        let handle = std::thread::spawn(|| {
            let orig = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE) };
            assert!(
                !orig.0.is_null(),
                "SetThreadDpiAwarenessContext(SYSTEM_AWARE) must succeed on Win10+/Win11"
            );
            assert!(
                !is_current_thread_per_monitor_dpi_v2(),
                "precondition: thread must start in SYSTEM_AWARE, not PerMonitorV2"
            );

            // 1. Direct guard entry + nested guard + exact restoration on Drop.
            {
                let outer = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
                assert!(outer.is_active());
                assert!(is_current_thread_per_monitor_dpi_v2());

                {
                    let inner = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
                    assert!(inner.is_active());
                    assert!(is_current_thread_per_monitor_dpi_v2());
                }
                assert!(
                    is_current_thread_per_monitor_dpi_v2(),
                    "dropping nested inner guard must keep thread in PerMonitorV2 until outer drops"
                );
            }

            assert!(
                unsafe {
                    AreDpiAwarenessContextsEqual(
                        GetThreadDpiAwarenessContext(),
                        DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
                    )
                    .as_bool()
                },
                "dropping outer guard must restore prior SYSTEM_AWARE context"
            );

            // 2. Closure helper round-trip & panic unwind restoration from UNAWARE.
            let _ = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE) };
            assert!(!is_current_thread_per_monitor_dpi_v2());

            let val = with_per_monitor_dpi_awareness_v2(|| {
                assert!(is_current_thread_per_monitor_dpi_v2());
                123usize
            });
            assert_eq!(val, 123);
            assert!(unsafe {
                AreDpiAwarenessContextsEqual(
                    GetThreadDpiAwarenessContext(),
                    DPI_AWARENESS_CONTEXT_UNAWARE,
                )
                .as_bool()
            });

            let panicked = std::panic::catch_unwind(|| {
                with_per_monitor_dpi_awareness_v2(|| {
                    assert!(is_current_thread_per_monitor_dpi_v2());
                    panic!("simulated panic inside PMv2 scope");
                });
            });
            assert!(panicked.is_err());
            assert!(
                unsafe {
                    AreDpiAwarenessContextsEqual(
                        GetThreadDpiAwarenessContext(),
                        DPI_AWARENESS_CONTEXT_UNAWARE,
                    )
                    .as_bool()
                },
                "panic unwind must still restore prior UNAWARE thread DPI context"
            );

            // 3. Query entrypoints preserve caller thread DPI context after returning physical metrics.
            let displays = enumerate_all_monitor_metrics();
            assert!(!displays.is_empty());
            let _primary = query_primary_monitor_metrics();
            let _hwnd_fallback = query_monitor_metrics_for_hwnd(0);
            assert!(unsafe {
                AreDpiAwarenessContextsEqual(
                    GetThreadDpiAwarenessContext(),
                    DPI_AWARENESS_CONTEXT_UNAWARE,
                )
                .as_bool()
            });

            let _ = unsafe { SetThreadDpiAwarenessContext(orig) };
        });
        handle.join().expect("dpi awareness guard worker thread panicked");
    }

    #[test]
    fn enable_process_per_monitor_dpi_v2_is_idempotent() {
        assert!(enable_process_per_monitor_dpi_v2());
        assert!(enable_process_per_monitor_dpi_v2());
        assert!(enable_per_monitor_dpi_v2());
    }
}
