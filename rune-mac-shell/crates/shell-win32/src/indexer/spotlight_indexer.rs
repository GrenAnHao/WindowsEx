use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
};

use crate::is_process_shutting_down;
use crate::window_tracker::{
    DockAppEntry, RunningWindowInfo, SystemLocale, detect_system_locale, normalize_path_key,
};

use super::categories::{AppCategory, SpotlightEntry};
use super::ranking::{
    filter_and_rank_apps, rank_spotlight_results_for_locale, sort_apps_for_display,
};
use super::roots::{AppScanRoot, DeferredScanSignal, resolve_known_folder_path};
use super::scanner::run_background_shortcut_scan;

/// Background indexer scanning all 4 Windows Known Folder application sources (Common Programs,
/// User Programs, User Desktop Depth=1, Public Desktop Depth=1) resolved dynamically via
/// `SHGetKnownFolderPath`, with blacklist cleaning and cross-source smart deduplication.
///
/// For zero-I/O cold startup, construct via [`Self::new_deferred`] and call
/// [`Self::trigger_scan_after`] with
/// `Duration::from_millis(super::roots::DEFAULT_SPOTLIGHT_SCAN_DELAY_MS)` strictly after Dock Frame 0
/// is presented.
#[derive(Clone)]
pub struct SpotlightIndexer {
    roots: Arc<Vec<AppScanRoot>>,
    launcher_roots: Arc<Vec<AppScanRoot>>,
    apps: Arc<RwLock<Vec<SpotlightEntry>>>,
    launcher_apps: Arc<RwLock<Vec<SpotlightEntry>>>,
    ready: Arc<AtomicBool>,
    scan_scheduled: Arc<AtomicBool>,
    scan_started: Arc<AtomicBool>,
    deferred_signal: Arc<(Mutex<DeferredScanSignal>, Condvar)>,
    locale_code: Arc<AtomicU8>,
}

impl SpotlightIndexer {
    /// Returns the canonical machine-wide Start Menu Programs directory
    /// (`FOLDERID_CommonPrograms`, falling back to `%ProgramData%\Microsoft\Windows\Start Menu\Programs`).
    pub fn programdata_programs_root() -> PathBuf {
        resolve_known_folder_path(&FOLDERID_CommonPrograms).unwrap_or_else(|| {
            std::env::var_os("ProgramData")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        })
    }

    /// Resolves all 4 Windows application sources dynamically via `SHGetKnownFolderPath`:
    /// 1. `FOLDERID_CommonPrograms` (recursive)
    /// 2. `FOLDERID_Programs` (recursive — WeChat, Clash Verge, VS Code, etc.)
    /// 3. `FOLDERID_Desktop` (strict Depth = 1, honors OneDrive & D:/E: folder redirection)
    /// 4. `FOLDERID_PublicDesktop` (strict Depth = 1)
    pub fn default_scan_roots() -> Vec<AppScanRoot> {
        let mut out = Vec::with_capacity(4);
        let mut seen = HashSet::new();

        let mut push_unique = |root: AppScanRoot| {
            let key = normalize_path_key(&root.path);
            if !key.is_empty() && seen.insert(key) {
                out.push(root);
            }
        };

        // 1. Machine-wide Start Menu Programs (recursive)
        push_unique(AppScanRoot::common_programs(Self::programdata_programs_root()));

        // 2. Current User Start Menu Programs (recursive)
        let user_programs = resolve_known_folder_path(&FOLDERID_Programs).or_else(|| {
            std::env::var_os("APPDATA").map(|ad| {
                PathBuf::from(ad)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
            })
        });
        if let Some(p) = user_programs {
            push_unique(AppScanRoot::user_programs(p));
        }

        // 3. Current User Desktop (strict Depth = 1, compatible with OneDrive / relocated Desktop)
        let user_desktop = resolve_known_folder_path(&FOLDERID_Desktop)
            .or_else(|| std::env::var_os("USERPROFILE").map(|up| PathBuf::from(up).join("Desktop")));
        if let Some(p) = user_desktop {
            push_unique(AppScanRoot::user_desktop(p));
        }

        // 4. Public Desktop (strict Depth = 1)
        let public_desktop = resolve_known_folder_path(&FOLDERID_PublicDesktop)
            .or_else(|| std::env::var_os("PUBLIC").map(|pub_dir| PathBuf::from(pub_dir).join("Desktop")));
        if let Some(p) = public_desktop {
            push_unique(AppScanRoot::public_desktop(p));
        }

        out
    }

    /// Returns the default 4 Start Menu & Desktop root paths resolved via `SHGetKnownFolderPath`.
    pub fn default_roots() -> Vec<PathBuf> {
        Self::default_scan_roots()
            .into_iter()
            .map(|r| r.path)
            .collect()
    }

    /// Creates a deferred [`SpotlightIndexer`] configured with all 4 dynamic Known Folder roots
    /// for both Spotlight and Apps Launcher **without** spawning any background thread or
    /// performing any disk I/O until [`Self::trigger_scan_after`] or [`Self::refresh`] is called.
    pub fn new_deferred() -> Self {
        let scan_roots = Self::default_scan_roots();
        Self::new_deferred_with_scan_roots(scan_roots.clone(), scan_roots)
    }

    /// Creates a deferred [`SpotlightIndexer`] with explicit [`AppScanRoot`] sets for Spotlight
    /// and Apps Launcher, performing zero disk I/O until triggered.
    pub fn new_deferred_with_scan_roots(
        roots: Vec<AppScanRoot>,
        launcher_roots: Vec<AppScanRoot>,
    ) -> Self {
        Self {
            roots: Arc::new(roots),
            launcher_roots: Arc::new(launcher_roots),
            apps: Arc::new(RwLock::new(Vec::new())),
            launcher_apps: Arc::new(RwLock::new(Vec::new())),
            ready: Arc::new(AtomicBool::new(false)),
            scan_scheduled: Arc::new(AtomicBool::new(false)),
            scan_started: Arc::new(AtomicBool::new(false)),
            deferred_signal: Arc::new((Mutex::new(DeferredScanSignal::Waiting), Condvar::new())),
            locale_code: Arc::new(AtomicU8::new(detect_system_locale() as u8)),
        }
    }

    /// Creates a deferred [`SpotlightIndexer`] with explicit `roots` and `launcher_roots`,
    /// performing zero disk I/O until [`Self::trigger_scan_after`] or [`Self::refresh`] is called.
    pub fn new_deferred_with_launcher_roots(
        roots: Vec<PathBuf>,
        launcher_roots: Vec<PathBuf>,
    ) -> Self {
        let s_roots = roots.into_iter().map(AppScanRoot::infer_from_path).collect();
        let l_roots = launcher_roots
            .into_iter()
            .map(AppScanRoot::infer_from_path)
            .collect();
        Self::new_deferred_with_scan_roots(s_roots, l_roots)
    }

    /// Creates a deferred [`SpotlightIndexer`] and immediately schedules its initial low-priority
    /// background scan to begin after `delay` (recommended `>= 300 ms`).
    pub fn start_delayed(delay: Duration) -> Self {
        let indexer = Self::new_deferred();
        indexer.trigger_scan_after(delay);
        indexer
    }

    /// Creates a deferred [`SpotlightIndexer`] for explicit `roots` / `launcher_roots` and
    /// schedules its initial low-priority background scan after `delay`.
    pub fn start_delayed_with_launcher_roots(
        roots: Vec<PathBuf>,
        launcher_roots: Vec<PathBuf>,
        delay: Duration,
    ) -> Self {
        let indexer = Self::new_deferred_with_launcher_roots(roots, launcher_roots);
        indexer.trigger_scan_after(delay);
        indexer
    }

    /// Starts scanning all 4 dynamic Start Menu & Desktop Known Folder directories on a
    /// background thread immediately for both Spotlight and Apps Launcher.
    pub fn start() -> Self {
        let scan_roots = Self::default_scan_roots();
        Self::start_with_scan_roots(scan_roots.clone(), scan_roots)
    }

    /// Starts scanning explicit [`AppScanRoot`] lists immediately on a background thread.
    pub fn start_with_scan_roots(
        roots: Vec<AppScanRoot>,
        launcher_roots: Vec<AppScanRoot>,
    ) -> Self {
        let indexer = Self::new_deferred_with_scan_roots(roots, launcher_roots);
        indexer.refresh();
        indexer
    }

    /// Starts scanning the provided root directories on a background thread (using the same roots
    /// for both Spotlight and Apps Launcher).
    pub fn start_with_roots(roots: Vec<PathBuf>) -> Self {
        Self::start_with_launcher_roots(roots.clone(), roots)
    }

    /// Starts scanning `roots` for Spotlight and `launcher_roots` exclusively for Apps Launcher.
    pub fn start_with_launcher_roots(roots: Vec<PathBuf>, launcher_roots: Vec<PathBuf>) -> Self {
        let indexer = Self::new_deferred_with_launcher_roots(roots, launcher_roots);
        indexer.refresh();
        indexer
    }

    /// Schedules the initial low-priority background shortcut scan after `delay`.
    ///
    /// Idempotent: subsequent calls after the initial scan has been scheduled or started are
    /// zero-cost no-ops, so calling this from Dock Frame-0 `on_frame_drawn` is completely safe.
    pub fn trigger_scan_after(&self, delay: Duration) {
        if self
            .scan_scheduled
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let roots = Arc::clone(&self.roots);
        let launcher_roots = Arc::clone(&self.launcher_roots);
        let apps = Arc::clone(&self.apps);
        let launcher_apps = Arc::clone(&self.launcher_apps);
        let ready = Arc::clone(&self.ready);
        let scan_started = Arc::clone(&self.scan_started);
        let deferred_signal = Arc::clone(&self.deferred_signal);

        let _ = thread::Builder::new()
            .name("shell-win32-spotlight-indexer-delayed".into())
            .spawn(move || {
                if !delay.is_zero() {
                    let deadline = Instant::now() + delay;
                    let (lock, cv) = &*deferred_signal;
                    let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while *sig == DeferredScanSignal::Waiting {
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let (next_sig, timeout_res) = cv
                            .wait_timeout(sig, deadline.saturating_duration_since(now))
                            .unwrap_or_else(|e| e.into_inner());
                        sig = next_sig;
                        if timeout_res.timed_out() {
                            break;
                        }
                    }
                    if *sig == DeferredScanSignal::Cancelled || is_process_shutting_down() {
                        return;
                    }
                }
                if is_process_shutting_down() {
                    return;
                }
                run_background_shortcut_scan(
                    &roots,
                    &launcher_roots,
                    &apps,
                    &launcher_apps,
                    &ready,
                    &scan_started,
                );
            });
    }

    /// Ensures the initial shortcut scan starts immediately if the user opens Spotlight or Apps
    /// Launcher before the deferred startup timer expires.
    pub fn ensure_scan_started(&self) {
        if self.has_scan_started() {
            return;
        }
        if !self.scan_scheduled.load(Ordering::Acquire) {
            self.refresh();
            return;
        }
        let (lock, cv) = &*self.deferred_signal;
        let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
        if *sig == DeferredScanSignal::Waiting {
            *sig = DeferredScanSignal::WakeNow;
            cv.notify_all();
        }
    }

    /// Returns `true` once a background disk scan has actually begun executing.
    pub fn has_scan_started(&self) -> bool {
        self.scan_started.load(Ordering::Acquire)
    }

    /// Updates the display [`SystemLocale`] used for built-in Spotlight command titles and subtitles.
    pub fn set_locale(&self, locale: SystemLocale) {
        self.locale_code.store(locale as u8, Ordering::Release);
    }

    /// Returns the currently configured Spotlight display [`SystemLocale`].
    pub fn locale(&self) -> SystemLocale {
        SystemLocale::from_u8(self.locale_code.load(Ordering::Acquire))
    }

    /// Updates the display locale (`true` = Simplified Chinese, `false` = English) used for built-in
    /// Spotlight command titles and subtitles.
    pub fn set_locale_is_zh(&self, is_zh: bool) {
        let locale = if is_zh {
            SystemLocale::ZhCn
        } else {
            SystemLocale::EnUs
        };
        self.set_locale(locale);
    }

    /// Returns the currently configured Spotlight display locale (`true` = Chinese).
    pub fn locale_is_zh(&self) -> bool {
        self.locale().is_chinese()
    }

    /// Triggers an immediate asynchronous low-priority background rescan of all configured
    /// shortcut directories (cancelling any pending unstarted deferred timer).
    pub fn refresh(&self) {
        self.scan_scheduled.store(true, Ordering::Release);
        {
            let (lock, cv) = &*self.deferred_signal;
            let mut sig = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *sig == DeferredScanSignal::Waiting {
                *sig = DeferredScanSignal::Cancelled;
                cv.notify_all();
            }
        }
        let roots = Arc::clone(&self.roots);
        let launcher_roots = Arc::clone(&self.launcher_roots);
        let apps = Arc::clone(&self.apps);
        let launcher_apps = Arc::clone(&self.launcher_apps);
        let ready = Arc::clone(&self.ready);
        let scan_started = Arc::clone(&self.scan_started);
        let _ = thread::Builder::new()
            .name("shell-win32-spotlight-indexer".into())
            .spawn(move || {
                run_background_shortcut_scan(
                    &roots,
                    &launcher_roots,
                    &apps,
                    &launcher_apps,
                    &ready,
                    &scan_started,
                );
            });
    }

    /// Returns `true` once the initial background scan has completed.
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Creates a pre-populated [`SpotlightIndexer`] without spawning background disk scans
    /// (useful for deterministic unit tests and offline previews).
    pub fn with_preloaded_apps(apps: Vec<SpotlightEntry>) -> Self {
        Self {
            roots: Arc::new(Vec::new()),
            launcher_roots: Arc::new(Vec::new()),
            apps: Arc::new(RwLock::new(apps.clone())),
            launcher_apps: Arc::new(RwLock::new(apps)),
            ready: Arc::new(AtomicBool::new(true)),
            scan_scheduled: Arc::new(AtomicBool::new(true)),
            scan_started: Arc::new(AtomicBool::new(true)),
            deferred_signal: Arc::new((Mutex::new(DeferredScanSignal::Cancelled), Condvar::new())),
            locale_code: Arc::new(AtomicU8::new(detect_system_locale() as u8)),
        }
    }

    /// Returns the number of indexed application shortcuts currently cached.
    pub fn app_count(&self) -> usize {
        self.apps.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Returns a deterministically sorted snapshot of all in-memory Spotlight-indexed applications
    /// without performing any filesystem I/O.
    pub fn list_apps_snapshot(&self) -> Vec<SpotlightEntry> {
        let mut apps = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        sort_apps_for_display(&mut apps);
        apps
    }

    /// Returns a deterministically sorted snapshot of the Dock Apps Launcher catalog sourced
    /// from all 4 dynamic Known Folders (Common Programs, User Programs, User Desktop Depth=1,
    /// Public Desktop Depth=1) with zero filesystem I/O.
    pub fn list_launcher_apps_snapshot(&self) -> Vec<SpotlightEntry> {
        let mut apps = self
            .launcher_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        sort_apps_for_display(&mut apps);
        apps
    }

    /// Filters and ranks the in-memory Spotlight-indexed applications by `category` and `query`.
    pub fn search_apps_localized(
        &self,
        query: &str,
        category: AppCategory,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let indexed = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        filter_and_rank_apps(&indexed, query, category, is_zh)
    }

    /// Filters and ranks the Dock Apps Launcher catalog across all 4 Known Folder sources
    /// by `category` and `query` (substring, fuzzy subsequence, and Chinese Pinyin initials).
    pub fn search_launcher_apps_localized(
        &self,
        query: &str,
        category: AppCategory,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let indexed = self
            .launcher_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        filter_and_rank_apps(&indexed, query, category, is_zh)
    }

    /// Searches Calculator, live `open_windows`, indexed applications, and built-in commands,
    /// returning at most `max_results` ranked [`SpotlightEntry`] items using [`Self::locale`].
    pub fn search(
        &self,
        query: &str,
        open_windows: &[RunningWindowInfo],
        max_results: usize,
    ) -> Vec<SpotlightEntry> {
        self.search_for_locale(query, open_windows, max_results, self.locale())
    }

    /// Searches with an explicit display [`SystemLocale`] while matching multilingual aliases.
    pub fn search_for_locale(
        &self,
        query: &str,
        open_windows: &[RunningWindowInfo],
        max_results: usize,
        locale: SystemLocale,
    ) -> Vec<SpotlightEntry> {
        if max_results == 0 {
            return Vec::new();
        }
        let indexed = self.apps.read().unwrap_or_else(|e| e.into_inner()).clone();
        rank_spotlight_results_for_locale(query, &indexed, open_windows, max_results, locale)
    }

    /// Searches with an explicit `is_zh` display locale while matching bilingual aliases.
    pub fn search_localized(
        &self,
        query: &str,
        open_windows: &[RunningWindowInfo],
        max_results: usize,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let locale = if is_zh {
            SystemLocale::ZhCn
        } else {
            SystemLocale::EnUs
        };
        self.search_for_locale(query, open_windows, max_results, locale)
    }

    /// Convenience search overload accepting `&[DockAppEntry]` directly from `DockSnapshot::apps`.
    pub fn search_with_dock_apps(
        &self,
        query: &str,
        dock_apps: &[DockAppEntry],
        max_results: usize,
    ) -> Vec<SpotlightEntry> {
        self.search_with_dock_apps_for_locale(query, dock_apps, max_results, self.locale())
    }

    /// Localized convenience search overload accepting `&[DockAppEntry]` for `locale`.
    pub fn search_with_dock_apps_for_locale(
        &self,
        query: &str,
        dock_apps: &[DockAppEntry],
        max_results: usize,
        locale: SystemLocale,
    ) -> Vec<SpotlightEntry> {
        let mut open_windows = Vec::new();
        for app in dock_apps {
            if !app.is_running {
                continue;
            }
            if app.windows.is_empty() {
                for &hwnd in &app.hwnds {
                    open_windows.push(RunningWindowInfo {
                        hwnd,
                        app_id: app.app_id.clone(),
                        window_aumid: None,
                        process_aumid: None,
                        title: app.title.clone(),
                        app_name: app.title.clone(),
                        exe_path: app.exe_path.clone(),
                        profile_directory: None,
                        is_minimized: false,
                    });
                }
            } else {
                for w in &app.windows {
                    open_windows.push(RunningWindowInfo {
                        hwnd: w.hwnd,
                        app_id: app.app_id.clone(),
                        window_aumid: None,
                        process_aumid: None,
                        title: if w.title.is_empty() {
                            app.title.clone()
                        } else {
                            w.title.clone()
                        },
                        app_name: app.title.clone(),
                        exe_path: app.exe_path.clone(),
                        profile_directory: None,
                        is_minimized: w.is_minimized,
                    });
                }
            }
        }
        self.search_for_locale(query, &open_windows, max_results, locale)
    }

    /// Localized convenience search overload accepting `&[DockAppEntry]`.
    pub fn search_with_dock_apps_localized(
        &self,
        query: &str,
        dock_apps: &[DockAppEntry],
        max_results: usize,
        is_zh: bool,
    ) -> Vec<SpotlightEntry> {
        let locale = if is_zh {
            SystemLocale::ZhCn
        } else {
            SystemLocale::EnUs
        };
        self.search_with_dock_apps_for_locale(query, dock_apps, max_results, locale)
    }
}
