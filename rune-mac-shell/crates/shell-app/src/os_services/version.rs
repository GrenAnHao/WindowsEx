//! Windows kernel build version detection backed by `windows-version`.
//!
//! Uses `windows_version::OsVersion::current()` (which calls `RtlGetVersion` cleanly under the
//! hood without manifest lying) and exposes deterministic Windows 11 build tier helpers.

use windows_version::OsVersion;

/// Minimum NT build number for Windows 11 21H2 (initial Windows 11 release).
pub const WIN11_21H2_BUILD: u32 = 22_000;
/// Minimum NT build number for Windows 11 22H2 (Mica Alt / rounded DWM backdrop upgrades).
pub const WIN11_22H2_BUILD: u32 = 22_621;
/// Minimum NT build number for Windows 11 24H2.
pub const WIN11_24H2_BUILD: u32 = 26_100;

/// Pure-Rust representation of the running Windows kernel version (`major.minor.build`, `pack`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OsBuildInfo {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub pack: u32,
}

impl OsBuildInfo {
    /// Constructs an [`OsBuildInfo`] explicitly (useful for unit tests and version gates).
    #[inline]
    pub const fn new(major: u32, minor: u32, build: u32, pack: u32) -> Self {
        Self {
            major,
            minor,
            build,
            pack,
        }
    }

    /// Converts a [`windows_version::OsVersion`] into [`OsBuildInfo`].
    #[inline]
    pub const fn from_os_version(version: OsVersion) -> Self {
        Self {
            major: version.major,
            minor: version.minor,
            build: version.build,
            pack: version.pack,
        }
    }

    /// Queries the real kernel version of the currently running Windows OS via
    /// `windows_version::OsVersion::current()`.
    #[inline]
    pub fn current() -> Self {
        Self::from_os_version(OsVersion::current())
    }

    /// Returns the OS Update Build Revision (`UBR`) number from `windows_version::revision()`.
    #[inline]
    pub fn revision() -> u32 {
        windows_version::revision()
    }

    /// Returns `true` if the running OS is a Windows Server edition.
    #[inline]
    pub fn is_server() -> bool {
        windows_version::is_server()
    }

    /// Returns `true` on Windows 11 21H2 (`build >= 22000`) or any future major OS version.
    #[inline]
    pub const fn is_win11_21h2_or_newer(&self) -> bool {
        self.major > 10 || (self.major == 10 && self.build >= WIN11_21H2_BUILD)
    }

    /// Returns `true` on Windows 11 22H2 (`build >= 22621`) or newer.
    #[inline]
    pub const fn is_win11_22h2_or_newer(&self) -> bool {
        self.major > 10 || (self.major == 10 && self.build >= WIN11_22H2_BUILD)
    }

    /// Returns `true` on Windows 11 24H2 (`build >= 26100`) or newer.
    #[inline]
    pub const fn is_win11_24h2_or_newer(&self) -> bool {
        self.major > 10 || (self.major == 10 && self.build >= WIN11_24H2_BUILD)
    }

    /// Returns a human-readable OS feature tier label for diagnostics and "About This PC".
    #[inline]
    pub const fn tier_label(&self) -> &'static str {
        if self.is_win11_24h2_or_newer() {
            "Windows 11 24H2+"
        } else if self.is_win11_22h2_or_newer() {
            "Windows 11 22H2+"
        } else if self.is_win11_21h2_or_newer() {
            "Windows 11 21H2+"
        } else if self.major >= 10 {
            "Windows 10"
        } else {
            "Windows Legacy"
        }
    }

    /// Formats the kernel version as `"{major}.{minor}.{build}"`.
    #[inline]
    pub fn formatted_build(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_kernel_version_reads_real_windows_build() {
        let current = OsBuildInfo::current();
        assert!(
            current.major >= 10 && current.build >= 10_240,
            "expected Windows 10/11 kernel build, got {current:?}"
        );
        assert!(!current.tier_label().is_empty());
        assert!(!current.formatted_build().is_empty());
    }

    #[test]
    fn win11_build_tier_boundaries_are_exact() {
        let legacy = OsBuildInfo::new(6, 3, 9600, 0);
        assert!(!legacy.is_win11_21h2_or_newer());
        assert!(!legacy.is_win11_22h2_or_newer());
        assert!(!legacy.is_win11_24h2_or_newer());
        assert_eq!(legacy.tier_label(), "Windows Legacy");

        let win10 = OsBuildInfo::new(10, 0, 19_045, 0);
        assert!(!win10.is_win11_21h2_or_newer());
        assert!(!win10.is_win11_22h2_or_newer());
        assert!(!win10.is_win11_24h2_or_newer());
        assert_eq!(win10.tier_label(), "Windows 10");

        let pre_21h2 = OsBuildInfo::new(10, 0, 21_999, 0);
        assert!(!pre_21h2.is_win11_21h2_or_newer());
        assert_eq!(pre_21h2.tier_label(), "Windows 10");

        let win11_21h2 = OsBuildInfo::new(10, 0, 22_000, 0);
        assert!(win11_21h2.is_win11_21h2_or_newer());
        assert!(!win11_21h2.is_win11_22h2_or_newer());
        assert!(!win11_21h2.is_win11_24h2_or_newer());
        assert_eq!(win11_21h2.tier_label(), "Windows 11 21H2+");

        let pre_22h2 = OsBuildInfo::new(10, 0, 22_620, 0);
        assert!(pre_22h2.is_win11_21h2_or_newer());
        assert!(!pre_22h2.is_win11_22h2_or_newer());

        let win11_22h2 = OsBuildInfo::new(10, 0, 22_621, 0);
        assert!(win11_22h2.is_win11_21h2_or_newer());
        assert!(win11_22h2.is_win11_22h2_or_newer());
        assert!(!win11_22h2.is_win11_24h2_or_newer());
        assert_eq!(win11_22h2.tier_label(), "Windows 11 22H2+");

        let pre_24h2 = OsBuildInfo::new(10, 0, 26_099, 0);
        assert!(pre_24h2.is_win11_22h2_or_newer());
        assert!(!pre_24h2.is_win11_24h2_or_newer());
        assert_eq!(pre_24h2.tier_label(), "Windows 11 22H2+");

        let win11_24h2 = OsBuildInfo::new(10, 0, 26_100, 0);
        assert!(win11_24h2.is_win11_21h2_or_newer());
        assert!(win11_24h2.is_win11_22h2_or_newer());
        assert!(win11_24h2.is_win11_24h2_or_newer());
        assert_eq!(win11_24h2.tier_label(), "Windows 11 24H2+");

        let future_major = OsBuildInfo::new(11, 0, 1_000, 0);
        assert!(future_major.is_win11_24h2_or_newer());
        assert_eq!(future_major.tier_label(), "Windows 11 24H2+");
    }
}
