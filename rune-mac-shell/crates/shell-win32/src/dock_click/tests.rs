use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, PostMessageW, SC_RESTORE, SWP_HIDEWINDOW, ShowWindow, WM_SYSCOMMAND,
};
use windows::core::w;

use crate::{Result, ShellWin32Error};

use super::*;

#[derive(Default)]
struct MockOps {
    calls: Vec<String>,
    launched: Vec<PathBuf>,
    revealed: Vec<PathBuf>,
    unhidden: Vec<isize>,
    hidden: Vec<(String, Vec<isize>)>,
    z_ordered: Vec<Vec<isize>>,
    focused: Vec<isize>,
    restored: Vec<isize>,
}

impl WindowActionOps for MockOps {
    fn launch_app(&mut self, path: &Path) -> Result<()> {
        self.calls.push(format!("launch:{}", path.display()));
        self.launched.push(path.to_path_buf());
        Ok(())
    }

    fn reveal_in_explorer(&mut self, path: &Path) -> Result<()> {
        self.calls.push(format!("reveal:{}", path.display()));
        self.revealed.push(path.to_path_buf());
        Ok(())
    }

    fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        self.calls.push(format!("unhide:{hwnds:?}"));
        self.unhidden.extend_from_slice(hwnds);
        Ok(())
    }

    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()> {
        self.calls.push(format!("hide:{app_id}:{hwnds:?}"));
        self.hidden.push((app_id.to_string(), hwnds.to_vec()));
        Ok(())
    }

    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()> {
        self.calls.push(format!("minimize:{hwnds:?}"));
        Ok(())
    }

    fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()> {
        self.calls.push(format!("zorder:{hwnds_back_to_front:?}"));
        self.z_ordered.push(hwnds_back_to_front.to_vec());
        Ok(())
    }

    fn focus_window(&mut self, hwnd: isize) -> Result<()> {
        self.calls.push(format!("focus:{hwnd}"));
        self.focused.push(hwnd);
        Ok(())
    }

    fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()> {
        self.calls.push(format!("restore:{hwnd}"));
        self.restored.push(hwnd);
        Ok(())
    }

    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> Result<()> {
        self.calls.push(format!(
            "switch_prev:{unhide_hwnds:?}:{z_order_back_to_front:?}:{focus_hwnd:?}"
        ));
        self.unhidden.extend_from_slice(unhide_hwnds);
        if !z_order_back_to_front.is_empty() {
            self.z_ordered.push(z_order_back_to_front.to_vec());
        }
        if let Some(h) = focus_hwnd {
            self.focused.push(h);
        }
        Ok(())
    }
}

#[test]
fn normal_click_four_branches_match_macos_spec() {
    // Branch A: not running -> launch + bounce.
    let mut ops = MockOps::default();
    let out_a = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "notepad".into(),
            exe_path: Some(PathBuf::from(r"C:\Windows\notepad.exe")),
            is_running: false,
            is_foreground_app: false,
            launch_anim_enabled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(out_a.should_bounce);
    assert_eq!(ops.launched.len(), 1);
    assert_eq!(out_a.minimized_calls, 0);

    // Branch B (background): 2 unminimized (front=102, back=101) + 1 minimized (103).
    // Must raise back-to-front [101, 102], focus 102 (or highest last_active_seq), NEVER touch 103!
    let mut ops = MockOps::default();
    let out_b_bg = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "chrome".into(),
            is_running: true,
            is_foreground_app: false,
            windows: vec![
                DockWindowInfo {
                    hwnd: 102,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 50,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 101,
                    is_minimized: false,
                    is_hidden: false,
                    last_active_seq: 30,
                    last_minimized_seq: 0,
                },
                DockWindowInfo {
                    hwnd: 103,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 10,
                    last_minimized_seq: 40,
                },
            ],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!out_b_bg.should_bounce);
    assert_eq!(ops.z_ordered, vec![vec![101, 102]]);
    assert_eq!(ops.focused, vec![102]);
    assert!(ops.restored.is_empty(), "minimized window 103 must NOT be touched");

    // Branch B (foreground plain click): toggle-minimizes visible windows into the Dock,
    // ordering non-foreground secondary windows first and foreground primary window strictly LAST!
    let mut ops = MockOps::default();
    let out_b_fg = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "chrome".into(),
            is_running: true,
            is_foreground_app: true,
            windows: vec![
                DockWindowInfo::new(102),
                DockWindowInfo::new(101),
                DockWindowInfo::new(100),
            ],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        out_b_fg.action,
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd: 102,
            all_hwnds: vec![100, 101, 102],
        }
    );
    assert_eq!(out_b_fg.minimized_calls, 3);
    assert_eq!(out_b_fg.cycled_calls, 0);
    assert_eq!(ops.calls, vec!["minimize:[100, 101, 102]"]);

    // Deleted `.lnk` launch_path falls back cleanly to an existing `exe_path`.
    let fallback_input = DockClickInput {
        app_id: "notepad".into(),
        launch_path: Some(PathBuf::from(
            r"C:\NonExistent_Rune_Test_Dir_99999\missing_shortcut.lnk",
        )),
        exe_path: Some(PathBuf::from(r"C:\Windows\System32\notepad.exe")),
        is_running: false,
        ..Default::default()
    };
    assert_eq!(
        fallback_input.effective_launch_path(),
        Some(Path::new(r"C:\Windows\System32\notepad.exe"))
    );

    // Branch C: all minimized -> restore ONLY the single most recently minimized window!
    let mut ops = MockOps::default();
    let out_c = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "chrome".into(),
            is_running: true,
            is_foreground_app: false,
            windows: vec![
                DockWindowInfo {
                    hwnd: 201,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 1,
                    last_minimized_seq: 10,
                },
                DockWindowInfo {
                    hwnd: 202,
                    is_minimized: true,
                    is_hidden: false,
                    last_active_seq: 2,
                    last_minimized_seq: 99,
                },
            ],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(out_c.restored_hwnds, vec![202]);
    assert_eq!(ops.restored, vec![202]);

    // Branch D: running, 0 windows -> reopen / launch.
    let mut ops = MockOps::default();
    let out_d = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "finder".into(),
            launch_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            is_running: true,
            is_foreground_app: false,
            windows: vec![],
            launch_anim_enabled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(out_d.should_bounce);
    assert_eq!(ops.launched.len(), 1);
}

#[test]
fn modifier_matrix_precedence_hide_reveal_and_single_app_focus() {
    // 1. Ctrl/Win + Alt + Click -> SingleAppFocus (activates target AND hides others).
    let mut ops = MockOps::default();
    let out = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            is_running: true,
            is_foreground_app: false,
            windows: vec![DockWindowInfo::new(10)],
            other_apps_windows: vec![OtherAppWindows {
                app_id: "chrome".into(),
                windows: vec![DockWindowInfo::new(20), DockWindowInfo::new(21)],
            }],
            modifiers: DockModifiers {
                ctrl: true,
                alt: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ops.focused, vec![10]);
    assert_eq!(ops.hidden, vec![("chrome".into(), vec![20, 21])]);
    assert_eq!(out.hidden_hwnds, vec![20, 21]);

    // 2. Ctrl/Win + Click -> Reveal in Explorer.
    let mut ops = MockOps::default();
    let out_rev = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            exe_path: Some(PathBuf::from(r"C:\Apps\Code.exe")),
            modifiers: DockModifiers {
                win: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ops.revealed, vec![PathBuf::from(r"C:\Apps\Code.exe")]);
    assert_eq!(
        out_rev.revealed_path,
        Some(PathBuf::from(r"C:\Apps\Code.exe"))
    );

    // 3. Alt + Click on foreground app -> Hide foreground & switch to previous app.
    let mut ops = MockOps::default();
    let out_alt = execute_dock_click(
        &mut ops,
        &DockClickInput {
            app_id: "code".into(),
            is_running: true,
            is_foreground_app: true,
            windows: vec![DockWindowInfo::new(10), DockWindowInfo::new(11)],
            previous_app_windows: vec![DockWindowInfo::new(30)],
            modifiers: DockModifiers {
                alt: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(ops.hidden, vec![("code".into(), vec![10, 11])]);
    assert_eq!(out_alt.focused_hwnd, Some(30));
}

#[test]
fn format_launch_file_arguments_quotes_paths_cleanly() {
    let args = format_launch_file_arguments(&[
        PathBuf::from(r"C:\Users\Me\My Doc.txt"),
        PathBuf::from(r"D:\Work\plan.md"),
    ]);
    assert_eq!(args, r#""C:\Users\Me\My Doc.txt" "D:\Work\plan.md""#);
}

#[test]
fn win32_hide_unhide_and_refused_hide_minimize_fallback_work_on_live_windows() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use std::sync::mpsc;
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
        PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE, TranslateMessage, WINDOWPOS,
        WM_CLOSE, WM_DESTROY, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOACTIVATE,
        WS_OVERLAPPEDWINDOW,
    };

    unsafe extern "system" fn normal_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    unsafe extern "system" fn veto_hide_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_WINDOWPOSCHANGING if lparam.0 != 0 => {
                let wp = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                wp.flags &= !SWP_HIDEWINDOW;
                LRESULT(0)
            }
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    let (tx, rx) = mpsc::channel::<(isize, isize)>();
    let join = thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let wc1 = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(normal_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneDockHideTestNormalWnd"),
            ..Default::default()
        };
        let wc2 = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(veto_hide_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneDockHideTestVetoWnd"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc1);
            let _ = RegisterClassExW(&wc2);
        }
        let h1 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockHideTestNormalWnd"),
                w!("RuneHideTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -16_000,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create normal test window");
        let h2 = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneDockHideTestVetoWnd"),
                w!("RuneHideTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -15_800,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create veto test window");
        unsafe {
            let _ = ShowWindow(h1, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(h2, SW_SHOWNOACTIVATE);
        }
        let _ = tx.send((h1.0 as isize, h2.0 as isize));

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });

    let (raw1, raw2) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
    let h1 = HWND(raw1 as *mut c_void);
    let h2 = HWND(raw2 as *mut c_void);
    assert!(unsafe { IsWindowVisible(h1) }.as_bool());
    assert!(unsafe { IsWindowVisible(h2) }.as_bool());

    let mut ops = Win32WindowActionOps;

    // 1. Standard hide + unhide roundtrip.
    let app1 = "test.dock.hide.live.roundtrip";
    ops.hide_app_windows(app1, &[raw1]).expect("hide normal");
    assert!(!unsafe { IsWindowVisible(h1) }.as_bool());
    assert_eq!(hidden_app_hwnds(app1), vec![raw1]);

    ops.unhide_windows(&[raw1]).expect("unhide normal");
    for _ in 0..20 {
        if unsafe { IsWindowVisible(h1) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(unsafe { IsWindowVisible(h1) }.as_bool());
    assert!(hidden_app_hwnds(app1).is_empty());

    // 2. Window that vetoes SW_HIDE: must NOT remain falsely registered as hidden, and must
    //    gracefully fall back to minimizing (`IsIconic`).
    let app2 = "test.dock.hide.veto.fallback";
    ops.hide_app_windows(app2, &[raw2])
        .expect("veto hide falls back to minimize");
    assert!(hidden_app_hwnds(app2).is_empty());
    assert!(unsafe { IsIconic(h2) }.as_bool());

    // Tear down both test windows cleanly.
    unsafe {
        let _ = PostMessageW(Some(h1), 0x0010, WPARAM(0), LPARAM(0));
        let _ = PostMessageW(Some(h2), 0x0010, WPARAM(0), LPARAM(0));
    }
    let _ = join.join();
    clear_app_hidden_hwnds(&[raw1, raw2]);
}

#[test]
fn live_win32_minimize_uses_syscommand_and_restore_roundtrips_cleanly() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
        PostQuitMessage, RegisterClassExW, SC_MINIMIZE, SW_SHOWNOACTIVATE, TranslateMessage,
        WM_CLOSE, WM_DESTROY, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW, WS_POPUP,
    };

    static SAW_SC_MINIMIZE: AtomicBool = AtomicBool::new(false);
    static SC_RESTORE_COUNT: AtomicUsize = AtomicUsize::new(0);
    SAW_SC_MINIMIZE.store(false, Ordering::SeqCst);
    SC_RESTORE_COUNT.store(0, Ordering::SeqCst);

    unsafe extern "system" fn syscommand_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == (SC_MINIMIZE as usize) => {
                SAW_SC_MINIMIZE.store(true, Ordering::SeqCst);
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == (SC_RESTORE as usize) => {
                SC_RESTORE_COUNT.fetch_add(1, Ordering::SeqCst);
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    unsafe extern "system" fn popup_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    let (tx, rx) = mpsc::channel::<(isize, isize)>();
    let join = thread::spawn(move || {
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let wc1 = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(syscommand_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneMinimizeSysCmdStdWnd"),
            ..Default::default()
        };
        let wc2 = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(popup_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("RuneMinimizeSysCmdPopWnd"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&wc1);
            let _ = RegisterClassExW(&wc2);
        }
        let h_std = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneMinimizeSysCmdStdWnd"),
                w!("RuneMinTest"),
                WS_OVERLAPPEDWINDOW,
                -16_000,
                -16_000,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create standard window");
        let h_pop = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("RuneMinimizeSysCmdPopWnd"),
                w!("RuneMinTest"),
                WS_POPUP,
                -16_000,
                -15_700,
                240,
                140,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .expect("create frameless popup window");
        unsafe {
            let _ = ShowWindow(h_std, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(h_pop, SW_SHOWNOACTIVATE);
        }
        let _ = tx.send((h_std.0 as isize, h_pop.0 as isize));

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });

    let (raw_std, raw_pop) = rx.recv_timeout(Duration::from_secs(3)).expect("hwnds");
    let h_std = HWND(raw_std as *mut c_void);
    let h_pop = HWND(raw_pop as *mut c_void);

    // 1. Standard WS_SYSMENU window minimizes via posted `WM_SYSCOMMAND(SC_MINIMIZE)`.
    crate::controls::minimize_window(raw_std).expect("minimize standard window");
    for _ in 0..30 {
        if unsafe { IsIconic(h_std) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        SAW_SC_MINIMIZE.load(Ordering::SeqCst),
        "minimize_window must post WM_SYSCOMMAND(SC_MINIMIZE) for cross-IL elevated app support"
    );
    assert!(unsafe { IsIconic(h_std) }.as_bool());

    // 2. Restoring via `restore_or_reopen_hwnd` clears `IsIconic` via a single `SC_RESTORE`
    //    without triggering relaunch or double-firing restore commands.
    let relaunched = restore_or_reopen_hwnd(raw_std, None).expect("restore standard window");
    assert!(!relaunched);
    assert!(!unsafe { IsIconic(h_std) }.as_bool());
    assert_eq!(
        SC_RESTORE_COUNT.load(Ordering::SeqCst),
        1,
        "restore_or_reopen_hwnd must deliver exactly one WM_SYSCOMMAND(SC_RESTORE)"
    );

    // 3. Frameless WS_POPUP without WS_SYSMENU falls back to ShowWindowAsync(SW_MINIMIZE).
    crate::controls::minimize_window(raw_pop).expect("minimize frameless popup window");
    for _ in 0..30 {
        if unsafe { IsIconic(h_pop) }.as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(unsafe { IsIconic(h_pop) }.as_bool());

    unsafe {
        let _ = PostMessageW(Some(h_std), 0x0010, WPARAM(0), LPARAM(0));
        let _ = PostMessageW(Some(h_pop), 0x0010, WPARAM(0), LPARAM(0));
    }
    let _ = join.join();
}

#[test]
fn atomic_restore_single_command_never_double_fires_and_respects_fallbacks() {
    struct MockAtomicOps {
        valid: bool,
        iconic: bool,
        owner_pid: u32,
        hung: bool,
        fail_post_sc_restore: bool,
        calls: Vec<String>,
        sc_restore_calls: usize,
        show_window_async_calls: usize,
        activate_calls: usize,
    }

    impl AtomicRestoreOps for MockAtomicOps {
        fn is_window(&self, _hwnd: isize) -> bool {
            self.valid
        }
        fn is_iconic(&self, _hwnd: isize) -> bool {
            self.iconic
        }
        fn window_owner_pid(&self, _hwnd: isize) -> u32 {
            self.owner_pid
        }
        fn is_hung_app_window(&self, _hwnd: isize) -> bool {
            self.hung
        }
        fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
            self.calls.push(format!("allow_fg:{owner_pid}"));
            true
        }
        fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
            self.sc_restore_calls += 1;
            self.calls.push(format!("post_sc_restore:{hwnd}"));
            if self.fail_post_sc_restore {
                Err(ShellWin32Error::InvalidState("UIPI ERROR_ACCESS_DENIED".into()))
            } else {
                Ok(())
            }
        }
        fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
            self.show_window_async_calls += 1;
            self.calls.push(format!("show_window_async_restore:{hwnd}"));
            Ok(())
        }
        fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()> {
            self.activate_calls += 1;
            self.calls.push(format!("activate:{hwnd}"));
            Ok(())
        }
    }

    // Case 1: Normal minimized window -> AllowSetForegroundWindow + single PostMessageW(SC_RESTORE),
    //         0 ShowWindow/ShowWindowAsync calls!
    let mut ops_ok = MockAtomicOps {
        valid: true,
        iconic: true,
        owner_pid: 4242,
        hung: false,
        fail_post_sc_restore: false,
        calls: Vec::new(),
        sc_restore_calls: 0,
        show_window_async_calls: 0,
        activate_calls: 0,
    };
    let res = restore_minimized_window_atomic_with(&mut ops_ok, 0x1001).unwrap();
    assert_eq!(res, AtomicRestoreOutcome::SysCommandRestore);
    assert_eq!(ops_ok.sc_restore_calls, 1);
    assert_eq!(ops_ok.show_window_async_calls, 0);
    assert_eq!(ops_ok.activate_calls, 0);
    assert_eq!(
        ops_ok.calls,
        vec!["allow_fg:4242", "post_sc_restore:4097"]
    );

    // Case 2: PostMessageW fails (e.g. UIPI error) -> fallback to single ShowWindowAsync(SW_RESTORE).
    let mut ops_err = MockAtomicOps {
        valid: true,
        iconic: true,
        owner_pid: 5151,
        hung: false,
        fail_post_sc_restore: true,
        calls: Vec::new(),
        sc_restore_calls: 0,
        show_window_async_calls: 0,
        activate_calls: 0,
    };
    let res_err = restore_minimized_window_atomic_with(&mut ops_err, 0x1002).unwrap();
    assert_eq!(
        res_err,
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::PostMessageFailed
        }
    );
    assert_eq!(ops_err.sc_restore_calls, 1);
    assert_eq!(ops_err.show_window_async_calls, 1);
    assert_eq!(
        ops_err.calls,
        vec![
            "allow_fg:5151",
            "post_sc_restore:4098",
            "show_window_async_restore:4098"
        ]
    );

    // Case 3: IsHungAppWindow == true -> skip PostMessageW, issue single ShowWindowAsync(SW_RESTORE).
    let mut ops_hung = MockAtomicOps {
        valid: true,
        iconic: true,
        owner_pid: 6262,
        hung: true,
        fail_post_sc_restore: false,
        calls: Vec::new(),
        sc_restore_calls: 0,
        show_window_async_calls: 0,
        activate_calls: 0,
    };
    let res_hung = restore_minimized_window_atomic_with(&mut ops_hung, 0x1003).unwrap();
    assert_eq!(
        res_hung,
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow
        }
    );
    assert_eq!(ops_hung.sc_restore_calls, 0);
    assert_eq!(ops_hung.show_window_async_calls, 1);
    assert_eq!(
        ops_hung.calls,
        vec!["allow_fg:6262", "show_window_async_restore:4099"]
    );

    // Case 4: Already non-minimized (IsIconic == false) -> ONLY activate, 0 restore commands.
    let mut ops_vis = MockAtomicOps {
        valid: true,
        iconic: false,
        owner_pid: 7373,
        hung: false,
        fail_post_sc_restore: false,
        calls: Vec::new(),
        sc_restore_calls: 0,
        show_window_async_calls: 0,
        activate_calls: 0,
    };
    let res_vis = restore_minimized_window_atomic_with(&mut ops_vis, 0x1004).unwrap();
    assert_eq!(res_vis, AtomicRestoreOutcome::AlreadyRestoredFocused);
    assert_eq!(ops_vis.sc_restore_calls, 0);
    assert_eq!(ops_vis.show_window_async_calls, 0);
    assert_eq!(ops_vis.activate_calls, 1);
    assert_eq!(ops_vis.calls, vec!["activate:4100"]);
}

#[test]
fn order_minimize_hwnds_secondary_first_always_places_foreground_primary_last() {
    assert_eq!(order_minimize_hwnds_secondary_first(10, &[10]), vec![10]);
    assert_eq!(
        order_minimize_hwnds_secondary_first(10, &[10, 20, 30]),
        vec![30, 20, 10]
    );
    assert_eq!(
        order_minimize_hwnds_secondary_first(20, &[10, 20, 30, 20, 0]),
        vec![30, 10, 20]
    );
}

