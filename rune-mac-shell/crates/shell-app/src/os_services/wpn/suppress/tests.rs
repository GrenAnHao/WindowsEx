use std::sync::atomic::AtomicUsize;

use super::*;

struct TempHkcuTreeGuard {
    subkey: String,
    marker_dir: PathBuf,
}

impl TempHkcuTreeGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let subkey = format!(r"Software\RuneMacShellTest\wpn_suppress_{pid}_{n}_{tag}");
        let _ = CURRENT_USER.remove_tree(&subkey);
        let _ = CURRENT_USER
            .create(&subkey)
            .expect("create isolated HKCU test key");
        let marker_dir =
            std::env::temp_dir().join(format!("rune-wpn-suppress-test-{pid}-{n}-{tag}"));
        let _ = std::fs::remove_dir_all(&marker_dir);
        std::fs::create_dir_all(&marker_dir).expect("create temp marker dir");
        Self { subkey, marker_dir }
    }

    fn marker_path(&self) -> PathBuf {
        self.marker_dir.join("wpn_suppress.json")
    }
}

impl Drop for TempHkcuTreeGuard {
    fn drop(&mut self) {
        let _ = CURRENT_USER.remove_tree(&self.subkey);
        let _ = std::fs::remove_dir_all(&self.marker_dir);
    }
}

#[test]
fn suppress_and_restore_when_original_value_is_absent() {
    let env = TempHkcuTreeGuard::new("none");
    let marker = env.marker_path();
    assert_eq!(read_toasts_enabled_under(CURRENT_USER, &env.subkey), None);

    let notify_count = AtomicUsize::new(0);
    let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {
        notify_count.fetch_add(1, Ordering::Relaxed);
    })
    .expect("enable suppression when original is None");

    assert_eq!(status.original_value, None);
    assert!(!status.user_originally_disabled);
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(0)
    );
    assert!(marker.is_file(), "backup marker must exist after enable");
    assert_eq!(notify_count.load(Ordering::Relaxed), 1);

    let restored = restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {
        notify_count.fetch_add(1, Ordering::Relaxed);
    })
    .expect("restore when original was None");
    assert!(restored);
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        None,
        "originally absent value must be deleted on restore"
    );
    assert!(!marker.exists(), "backup marker must be deleted on restore");
    assert_eq!(notify_count.load(Ordering::Relaxed), 2);

    // Second restore is strictly idempotent.
    let second = restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {
        notify_count.fetch_add(1, Ordering::Relaxed);
    })
    .expect("idempotent second restore");
    assert!(!second);
    assert_eq!(notify_count.load(Ordering::Relaxed), 2);
}

#[test]
fn suppress_and_restore_when_original_value_is_zero() {
    let env = TempHkcuTreeGuard::new("zero");
    let marker = env.marker_path();
    write_toasts_enabled_under(CURRENT_USER, &env.subkey, 0).unwrap();

    let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {})
        .expect("enable suppression when original is Some(0)");
    assert_eq!(status.original_value, Some(0));
    assert!(
        status.user_originally_disabled,
        "original 0 must set user_originally_disabled=true"
    );
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(0)
    );

    let restored =
        restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
    assert!(restored);
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(0),
        "originally 0 value must be restored back to 0"
    );
    assert!(!marker.exists());
}

#[test]
fn suppress_and_restore_when_original_value_is_one() {
    let env = TempHkcuTreeGuard::new("one");
    let marker = env.marker_path();
    write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

    let status = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {})
        .expect("enable suppression when original is Some(1)");
    assert_eq!(status.original_value, Some(1));
    assert!(!status.user_originally_disabled);
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(0)
    );

    let restored =
        restore_from_backup_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
    assert!(restored);
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(1),
        "originally 1 value must be restored back to 1"
    );
    assert!(!marker.exists());
}

#[test]
fn stale_marker_startup_check_restores_when_disabled_and_preserves_when_enabled() {
    let env = TempHkcuTreeGuard::new("stale");
    let marker = env.marker_path();
    write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

    // Simulate a crashed previous run: backup recorded original=1 and registry left at 0.
    let _ = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(0)
    );

    // Case A: Restart with takeover enabled -> preserve original=1, do NOT think user disabled.
    let action_keep = check_and_restore_stale_marker_with(
        CURRENT_USER,
        &env.subkey,
        &marker,
        true,
        || {},
    )
    .unwrap();
    assert_eq!(
        action_keep,
        StaleMarkerAction::PreservedForTakeover {
            original_value: Some(1),
        }
    );
    let reengaged = enable_suppression_with(CURRENT_USER, &env.subkey, &marker, || {}).unwrap();
    assert_eq!(reengaged.original_value, Some(1));
    assert!(!reengaged.user_originally_disabled);

    // Case B: Restart with takeover disabled -> restore original=1 and remove marker.
    let action_restore = check_and_restore_stale_marker_with(
        CURRENT_USER,
        &env.subkey,
        &marker,
        false,
        || {},
    )
    .unwrap();
    assert_eq!(
        action_restore,
        StaleMarkerAction::RestoredFromCrash {
            original_value: Some(1),
        }
    );
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(1)
    );
    assert!(!marker.exists());

    // Case C: Clean startup when no marker exists.
    let action_clean = check_and_restore_stale_marker_with(
        CURRENT_USER,
        &env.subkey,
        &marker,
        false,
        || {},
    )
    .unwrap();
    assert_eq!(action_clean, StaleMarkerAction::Clean);
}

#[test]
fn backup_failure_never_mutates_registry() {
    let env = TempHkcuTreeGuard::new("backup_fail");
    write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

    // Point marker_path at an existing directory so atomic backup write MUST fail.
    let bad_marker = env.marker_dir.clone();
    let err = enable_suppression_with(CURRENT_USER, &env.subkey, &bad_marker, || {});
    assert!(err.is_err(), "writing backup onto a directory must fail");
    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(1),
        "registry must remain untouched when backup fails"
    );
}

#[test]
fn suppress_guard_restores_automatically_on_drop() {
    let env = TempHkcuTreeGuard::new("guard_drop");
    let marker = env.marker_path();
    write_toasts_enabled_under(CURRENT_USER, &env.subkey, 1).unwrap();

    {
        let guard = SuppressGuard::engage_isolated(env.subkey.clone(), marker.clone())
            .expect("engage isolated SuppressGuard");
        assert_eq!(guard.original_value(), Some(1));
        assert!(!guard.user_originally_disabled());
        assert_eq!(
            read_toasts_enabled_under(CURRENT_USER, &env.subkey),
            Some(0)
        );
        assert!(marker.is_file());
    }

    assert_eq!(
        read_toasts_enabled_under(CURRENT_USER, &env.subkey),
        Some(1),
        "SuppressGuard::drop must restore original registry value"
    );
    assert!(!marker.exists());
}
