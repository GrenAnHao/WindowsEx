
#[test]
fn spec_atomic_restore_single_command_contract_via_window_action_ops() {
    use shell_win32::{
        AtomicRestoreOutcome, RestoreFallbackReason, ShellWin32Error,
        execute_atomic_restore_via_window_ops,
    };

    struct AtomicMockWindowOps {
        iconic: bool,
        hung: bool,
        fail_post: bool,
        pid: u32,
        allow_fg_pids: Vec<u32>,
        sc_restore_count: usize,
        sw_restore_count: usize,
        focus_count: usize,
    }

    impl WindowActionOps for AtomicMockWindowOps {
        fn launch_app(&mut self, _path: &Path) -> ShellWin32Result<()> {
            Ok(())
        }
        fn reveal_in_explorer(&mut self, _path: &Path) -> ShellWin32Result<()> {
            Ok(())
        }
        fn unhide_windows(&mut self, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn hide_app_windows(&mut self, _app_id: &str, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn minimize_app_windows(&mut self, _hwnds: &[isize]) -> ShellWin32Result<()> {
            Ok(())
        }
        fn bring_to_front_preserving_z_order(
            &mut self,
            _hwnds_back_to_front: &[isize],
        ) -> ShellWin32Result<()> {
            Ok(())
        }
        fn focus_window(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.focus_count += 1;
            Ok(())
        }
        fn restore_minimized_window(&mut self, hwnd: isize) -> ShellWin32Result<()> {
            execute_atomic_restore_via_window_ops(self, hwnd).map(|_| ())
        }
        fn switch_to_previous_app(
            &mut self,
            _unhide_hwnds: &[isize],
            _z_order_back_to_front: &[isize],
            _focus_hwnd: Option<isize>,
        ) -> ShellWin32Result<()> {
            Ok(())
        }
        fn is_window_iconic(&self, _hwnd: isize) -> bool {
            self.iconic
        }
        fn window_owner_pid(&self, _hwnd: isize) -> u32 {
            self.pid
        }
        fn is_hung_app_window(&self, _hwnd: isize) -> bool {
            self.hung
        }
        fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
            self.allow_fg_pids.push(owner_pid);
            true
        }
        fn post_syscommand_restore(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.sc_restore_count += 1;
            if self.fail_post {
                Err(ShellWin32Error::InvalidState("access denied".into()))
            } else {
                Ok(())
            }
        }
        fn show_window_async_restore(&mut self, _hwnd: isize) -> ShellWin32Result<()> {
            self.sw_restore_count += 1;
            Ok(())
        }
    }

    // 1. Responsive iconic window: single PostMessageW(SC_RESTORE), 0 ShowWindowAsync(SW_RESTORE).
    let mut ok_ops = AtomicMockWindowOps {
        iconic: true,
        hung: false,
        fail_post: false,
        pid: 9001,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut ok_ops, 0x2001).unwrap(),
        AtomicRestoreOutcome::SysCommandRestore
    );
    assert_eq!(ok_ops.allow_fg_pids, vec![9001]);
    assert_eq!(ok_ops.sc_restore_count, 1);
    assert_eq!(ok_ops.sw_restore_count, 0);
    assert_eq!(ok_ops.focus_count, 0);

    // 2. PostMessageW error: falls back strictly to single ShowWindowAsync(SW_RESTORE).
    let mut err_ops = AtomicMockWindowOps {
        iconic: true,
        hung: false,
        fail_post: true,
        pid: 9002,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut err_ops, 0x2002).unwrap(),
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::PostMessageFailed
        }
    );
    assert_eq!(err_ops.sc_restore_count, 1);
    assert_eq!(err_ops.sw_restore_count, 1);

    // 3. Hung window: bypasses PostMessageW and falls back to single ShowWindowAsync(SW_RESTORE).
    let mut hung_ops = AtomicMockWindowOps {
        iconic: true,
        hung: true,
        fail_post: false,
        pid: 9003,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut hung_ops, 0x2003).unwrap(),
        AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow
        }
    );
    assert_eq!(hung_ops.sc_restore_count, 0);
    assert_eq!(hung_ops.sw_restore_count, 1);

    // 4. Non-iconic window: activates without sending any restore command.
    let mut vis_ops = AtomicMockWindowOps {
        iconic: false,
        hung: false,
        fail_post: false,
        pid: 9004,
        allow_fg_pids: Vec::new(),
        sc_restore_count: 0,
        sw_restore_count: 0,
        focus_count: 0,
    };
    assert_eq!(
        execute_atomic_restore_via_window_ops(&mut vis_ops, 0x2004).unwrap(),
        AtomicRestoreOutcome::AlreadyRestoredFocused
    );
    assert_eq!(vis_ops.sc_restore_count, 0);
    assert_eq!(vis_ops.sw_restore_count, 0);
    assert_eq!(vis_ops.focus_count, 1);
}
