use std::path::PathBuf;

use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

use crate::ComGuard;
use crate::raii::OwnedCoTaskMemPwstr;
use crate::window_tracker::normalize_path_key;

/// Recommended default delay (`350 ms`, strictly `>= 300 ms`) after Dock Frame 0 before
/// [`super::spotlight_indexer::SpotlightIndexer`] begins scanning
/// `%ProgramData%\Microsoft\Windows\Start Menu\Programs` and resolving `.lnk` shortcuts on a
/// low-priority background thread.
pub const DEFAULT_SPOTLIGHT_SCAN_DELAY_MS: u64 = 350;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeferredScanSignal {
    Waiting,
    WakeNow,
    Cancelled,
}

/// Origin classification of an application scan root (Start Menu Programs vs. Desktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanRootKind {
    CommonPrograms,
    UserPrograms,
    UserDesktop,
    PublicDesktop,
}

impl ScanRootKind {
    /// Merge priority during cross-source deduplication (Desktop takes precedence over Start Menu).
    #[inline]
    pub const fn merge_priority(self) -> u8 {
        match self {
            Self::UserDesktop => 4,
            Self::PublicDesktop => 3,
            Self::UserPrograms => 2,
            Self::CommonPrograms => 1,
        }
    }

    #[inline]
    pub const fn is_desktop(self) -> bool {
        matches!(self, Self::UserDesktop | Self::PublicDesktop)
    }
}

/// Configured directory source scanned by [`super::spotlight_indexer::SpotlightIndexer`] and Apps
/// Launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppScanRoot {
    pub path: PathBuf,
    pub kind: ScanRootKind,
    /// `true` for Start Menu Programs (recursive up to depth 6), `false` for Desktop (strict Depth = 1).
    pub recursive: bool,
    /// `true` for Desktop directories (permits top-level green `.exe` apps & gets dedup priority).
    pub is_desktop: bool,
}

impl AppScanRoot {
    pub fn common_programs(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::CommonPrograms,
            recursive: true,
            is_desktop: false,
        }
    }

    pub fn user_programs(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::UserPrograms,
            recursive: true,
            is_desktop: false,
        }
    }

    pub fn user_desktop(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::UserDesktop,
            recursive: false,
            is_desktop: true,
        }
    }

    pub fn public_desktop(path: PathBuf) -> Self {
        Self {
            path,
            kind: ScanRootKind::PublicDesktop,
            recursive: false,
            is_desktop: true,
        }
    }

    /// Infers an [`AppScanRoot`] from a bare directory path (used by legacy `Vec<PathBuf>` constructors).
    pub(super) fn infer_from_path(path: PathBuf) -> Self {
        let norm_lower = normalize_path_key(&path);
        if let Some(ud) = resolve_known_folder_path(&FOLDERID_Desktop)
            && normalize_path_key(&ud) == norm_lower
        {
            return Self::user_desktop(path);
        }
        if let Some(pd) = resolve_known_folder_path(&FOLDERID_PublicDesktop)
            && normalize_path_key(&pd) == norm_lower
        {
            return Self::public_desktop(path);
        }
        let leaf = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if leaf == "desktop" || leaf == "public_desktop" || leaf == "user_desktop" || leaf == "桌面"
        {
            if leaf.contains("public") {
                Self::public_desktop(path)
            } else {
                Self::user_desktop(path)
            }
        } else if leaf.contains("user") || norm_lower.contains("\\appdata\\") {
            Self::user_programs(path)
        } else {
            Self::common_programs(path)
        }
    }
}

pub(super) fn resolve_known_folder_path(folder_id: &GUID) -> Option<PathBuf> {
    let _com = ComGuard::init_sta();
    let pwstr = unsafe { SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) }.ok()?;
    let guard = OwnedCoTaskMemPwstr::from_raw(pwstr)?;
    let s = guard.to_string_lossy();
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}
