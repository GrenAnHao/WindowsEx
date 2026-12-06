use super::*;

#[test]
fn drop_zone_effect_maps_to_expected_win32_dropeffect() {
    assert_eq!(DropZoneEffect::None.to_dropeffect(), DROPEFFECT_NONE);
    assert_eq!(DropZoneEffect::OpenApp.to_dropeffect(), DROPEFFECT_COPY);
    assert_eq!(DropZoneEffect::RecycleBin.to_dropeffect(), DROPEFFECT_MOVE);

    // Completion effect on `IDropTarget::Drop` must use Optimized Move (`DROPEFFECT_NONE`)
    // for RecycleBin so Explorer never permanently deletes source files itself.
    assert_eq!(
        DropZoneEffect::None.to_drop_completion_effect(),
        DROPEFFECT_NONE
    );
    assert_eq!(
        DropZoneEffect::OpenApp.to_drop_completion_effect(),
        DROPEFFECT_COPY
    );
    assert_eq!(
        DropZoneEffect::RecycleBin.to_drop_completion_effect(),
        DROPEFFECT_NONE
    );
}

#[test]
fn ole_recycle_bin_drop_marks_optimized_move_on_real_shell_data_object() {
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};

    std::thread::spawn(|| {
        let _ole = OleThreadGuard::init().expect("OleThreadGuard::init");
        let tmp_path = std::env::temp_dir().join(format!(
            "rune_ole_opt_move_test_{}.txt",
            std::process::id()
        ));
        std::fs::write(&tmp_path, b"ole recycle bin optimized move test")
            .expect("write temp file");

        let wide_path = HSTRING::from(tmp_path.as_os_str());
        let shell_item: IShellItem =
            unsafe { SHCreateItemFromParsingName(&wide_path, None) }.expect("SHCreateItem");
        let data_obj: IDataObject =
            unsafe { shell_item.BindToHandler(None, &BHID_DataObject) }.expect("BHID_DataObject");

        let seen_files = Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        let seen_cb = Arc::clone(&seen_files);
        let target: IDropTarget = DockOleDropTarget {
            hwnd: 0,
            has_files: AtomicBool::new(false),
            handler: Arc::new(move |ev| match ev {
                DropTargetEvent::DragEnter { .. } | DropTargetEvent::DragOver { .. } => {
                    DropZoneEffect::RecycleBin
                }
                DropTargetEvent::Drop { files, .. } => {
                    *seen_cb.lock().unwrap() = files;
                    DropZoneEffect::RecycleBin
                }
                DropTargetEvent::DragLeave => DropZoneEffect::None,
            }),
        }
        .into();

        let pt = POINTL { x: 100, y: 20 };
        let mut enter_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        unsafe {
            target
                .DragEnter(&data_obj, MODIFIERKEYS_FLAGS(0), pt, &mut enter_effect)
                .expect("DragEnter");
        }
        assert_eq!(
            enter_effect, DROPEFFECT_MOVE,
            "DragEnter over RecycleBin must show DROPEFFECT_MOVE cursor"
        );

        let mut over_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        unsafe {
            target
                .DragOver(MODIFIERKEYS_FLAGS(0), pt, &mut over_effect)
                .expect("DragOver");
        }
        assert_eq!(
            over_effect, DROPEFFECT_MOVE,
            "DragOver RecycleBin must preserve DROPEFFECT_MOVE cursor"
        );

        let mut drop_effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        unsafe {
            target
                .Drop(&data_obj, MODIFIERKEYS_FLAGS(0), pt, &mut drop_effect)
                .expect("Drop");
        }
        assert_eq!(
            drop_effect, DROPEFFECT_NONE,
            "Drop on RecycleBin must return DROPEFFECT_NONE (Optimized Move) so Explorer never unlinks source"
        );
        assert_eq!(
            seen_files.lock().unwrap().as_slice(),
            std::slice::from_ref(&tmp_path)
        );
        assert!(
            tmp_path.exists(),
            "source file must remain intact on disk until recycle_files() moves it to $Recycle.Bin"
        );

        // Verify CFSTR_PERFORMEDDROPEFFECT == DROPEFFECT_NONE (0) and
        // CFSTR_LOGICALPERFORMEDDROPEFFECT == DROPEFFECT_MOVE (2) on the real Shell IDataObject!
        let read_dword_fmt = |name: PCWSTR| -> Option<u32> {
            let cf = unsafe { RegisterClipboardFormatW(name) };
            let fmt = FORMATETC {
                cfFormat: cf as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let stg = OwnedStgMedium(unsafe { data_obj.GetData(&fmt) }.ok()?);
            let ptr = unsafe { GlobalLock(stg.0.u.hGlobal) } as *const u32;
            let val = (!ptr.is_null()).then(|| unsafe { ptr.read_unaligned() });
            if !ptr.is_null() {
                unsafe {
                    let _ = GlobalUnlock(stg.0.u.hGlobal);
                }
            }
            val
        };
        assert_eq!(
            read_dword_fmt(w!("Performed DropEffect")),
            Some(DROPEFFECT_NONE.0)
        );
        assert_eq!(
            read_dword_fmt(w!("Logical Performed DropEffect")),
            Some(DROPEFFECT_MOVE.0)
        );

        let _ = std::fs::remove_file(&tmp_path);
    })
    .join()
    .expect("ole_recycle_bin_drop test thread");
}

#[test]
fn format_double_null_file_list_separates_items_and_double_terminates() {
    let encoded = format_double_null_file_list(&[
        PathBuf::from(r"C:\Temp\a.txt"),
        PathBuf::from(""),
        PathBuf::from(r"D:\Work\b.png"),
    ]);
    let expected: Vec<u16> = "C:\\Temp\\a.txt\0D:\\Work\\b.png\0\0"
        .encode_utf16()
        .collect();
    assert_eq!(encoded, expected);

    assert_eq!(format_double_null_file_list(&[]), vec![0u16, 0u16]);
}

#[test]
fn recycle_and_open_reject_empty_file_lists_safely() {
    assert!(recycle_files(&[]).is_err());
    assert!(recycle_files(&[PathBuf::from("   ")]).is_err());
    assert!(open_files_with_target(None, None, &[]).is_err());
    assert!(open_files_with_target(None, None, &[PathBuf::from("")]).is_err());
}

#[test]
fn resolve_packaged_aumid_parses_prefixes_and_ignores_plain_exes() {
    assert_eq!(
        resolve_packaged_aumid(
            Some(Path::new(r"shell:AppsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App")),
            None
        ),
        Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into())
    );
    assert_eq!(
        resolve_packaged_aumid(
            None,
            Some("aumid:Microsoft.Windows.Photos_8wekyb3d8bbwe!App")
        ),
        Some("Microsoft.Windows.Photos_8wekyb3d8bbwe!App".into())
    );
    assert_eq!(
        resolve_packaged_aumid(Some(Path::new(r"C:\Windows\notepad.exe")), None),
        None
    );

    // Byte offsets 6 and 17 inside UTF-8 CJK characters must never panic.
    let byte6_cjk = Path::new(r"D:\a软件\app.exe");
    let byte17_cjk = Path::new(r"C:\Users\张三丰\AppData\Local\Temp\demo.exe");
    assert_eq!(
        resolve_packaged_aumid(Some(byte6_cjk), Some("张三丰!App")),
        Some("张三丰!App".into())
    );
    assert_eq!(resolve_packaged_aumid(Some(byte17_cjk), Some("a张三")), None);
    let dummy_file = PathBuf::from(r"C:\Windows\System32\RuneNonExistentDropTest.txt");
    let _ = open_files_with_target(Some(byte6_cjk), None, std::slice::from_ref(&dummy_file));
    let _ = open_files_with_target(Some(byte17_cjk), None, &[dummy_file]);
}

#[test]
fn ole_thread_guard_blocks_mta_hijack_and_allows_backdrop_and_drop_target() {
    let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use std::sync::Once;
    use shell_compositor::{
        BackdropStyle, HostBackdropController, release_thread_backdrop_state,
    };
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    static REG_ONCE: Once = Once::new();

    std::thread::spawn(|| {
        let _ole_main = OleThreadGuard::init().expect("OleThreadGuard::init");

        let mta_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        assert_eq!(
            mta_hr, RPC_E_CHANGED_MODE,
            "MTA hijack must fail with RPC_E_CHANGED_MODE after OleThreadGuard::init"
        );

        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default() }.into();
        REG_ONCE.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst,
                lpszClassName: w!("RuneOleDropTestWnd"),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassW(&wc);
            }
        });

        let menubar_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("RuneOleDropTestWnd"),
                w!("MenuBarOleTest"),
                WS_POPUP,
                0,
                0,
                64,
                28,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW(menubar)")
        };
        let dock_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("RuneOleDropTestWnd"),
                w!("DockOleTest"),
                WS_POPUP,
                0,
                40,
                128,
                64,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW(dock)")
        };

        let menubar_backdrop = HostBackdropController::attach_with_style(
            menubar_hwnd.0 as isize,
            BackdropStyle::dock_and_menubar(),
        )
        .expect("menubar backdrop");
        let dock_drop = OleDropTargetGuard::register(
            dock_hwnd.0 as isize,
            Arc::new(|_| DropZoneEffect::None),
        )
        .expect("dock OleDropTargetGuard");
        let dock_backdrop = HostBackdropController::attach_with_style(
            dock_hwnd.0 as isize,
            BackdropStyle::dock_and_menubar(),
        )
        .expect("dock backdrop");

        drop(dock_backdrop);
        drop(dock_drop);
        drop(menubar_backdrop);
        unsafe {
            let _ = DestroyWindow(dock_hwnd);
            let _ = DestroyWindow(menubar_hwnd);
        }
        release_thread_backdrop_state();
        drop(_ole_main);
    })
    .join()
    .expect("ole_thread_guard test thread");
}
