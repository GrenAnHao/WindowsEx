use super::state_machine::{
    GENIE_RESTORE_COMMIT_U, GENIE_SETTLE_EPS_U, GeniePhase, GenieTarget, GenieTick,
};

/// How the real window is kept invisible while the sheet flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieCloakPath {
    /// Path A: the real window sits at LWA_ALPHA = 1 for the whole session (zero SC calls mid-flight).
    LayeredAlpha,
    /// Path B: UpdateLayeredWindow / UIPI windows that cannot be cloaked.
    Uncloakable,
}

/// Win32 side effects the session may emit, strictly at commit / convergence points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieWin32Command {
    /// Path A session start: cloak at LWA_ALPHA = 1 (zero flash while iconic).
    CloakWindow,
    /// Path B minimize right after Frame 0: single SC_MINIMIZE to the primary only.
    MinimizePrimaryNow,
    /// Path A restore commit at u <= GENIE_RESTORE_COMMIT_U: single non-blocking SC_RESTORE.
    CommitRestore,
    /// Path B HandoffHold cancelled toward Minimized: SC_MINIMIZE before the sheet shrinks.
    MinimizePrimaryLeavingHold,
    /// Path A converged at u = 1: SC_MINIMIZE group (if non-iconic) + wait iconic + uncloak (no focus).
    PathASettleMinimized,
    /// Path A converged at u = 0: uncloak (LWA_ALPHA = 255) + foreground activation.
    PathASettleRestored,
    /// Path B converged at u = 1: SC_MINIMIZE group (if non-iconic) + wait iconic.
    PathBSettleMinimized,
    /// Path B converged at u = 0: enter HandoffHold (single SC_RESTORE under the opaque cover).
    PathBSettleRestored,
}

impl GenieWin32Command {
    /// Commands that may post SC_MINIMIZE (exactly once each).
    #[inline]
    pub const fn may_minimize(self) -> bool {
        matches!(
            self,
            Self::MinimizePrimaryNow
                | Self::MinimizePrimaryLeavingHold
                | Self::PathASettleMinimized
                | Self::PathBSettleMinimized
        )
    }

    /// Commands that may post SC_RESTORE (exactly once each).
    #[inline]
    pub const fn may_restore(self) -> bool {
        matches!(
            self,
            Self::CommitRestore | Self::PathASettleRestored | Self::PathBSettleRestored
        )
    }
}

/// Generation-tagged deferred finalize: resolves to its command only while generation is current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenieDeferredCommand {
    pub generation: u64,
    pub command: GenieWin32Command,
}

impl GenieDeferredCommand {
    #[inline]
    pub const fn new(generation: u64, command: GenieWin32Command) -> Self {
        Self { generation, command }
    }

    #[inline]
    pub const fn is_stale(self, current_generation: u64) -> bool {
        self.generation != current_generation
    }

    /// Some(command) iff current_generation matches; None short-circuits the stale callback.
    #[inline]
    pub const fn resolve(self, current_generation: u64) -> Option<GenieWin32Command> {
        if self.is_stale(current_generation) {
            None
        } else {
            Some(self.command)
        }
    }
}

/// Controller belief about the real window's Win32 state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenieHandoffFlags {
    pub is_iconic: bool,
    pub restore_committed: bool,
}

/// Pure planner deciding WHICH Win32 commands fire WHEN, with exactly-once semantics per
/// generation. Mid-flight reversals emit zero SC commands for Path A; Path B emits SC_MINIMIZE
/// only when a cancelled hold would otherwise expose the restored window.
#[derive(Debug, Clone)]
pub struct GenieHandoffPlanner {
    path: GenieCloakPath,
    flags: GenieHandoffFlags,
    generation: u64,
    deferred: Option<GenieDeferredCommand>,
}

impl GenieHandoffPlanner {
    pub fn new(
        path: GenieCloakPath,
        is_iconic: bool,
        generation: u64,
        target: GenieTarget,
    ) -> Self {
        Self {
            path,
            flags: GenieHandoffFlags {
                is_iconic,
                restore_committed: !is_iconic,
            },
            generation,
            deferred: Some(GenieDeferredCommand::new(
                generation,
                Self::finalize_command_for(path, target),
            )),
        }
    }

    /// Convergence command for (path, target).
    #[inline]
    pub const fn finalize_command_for(
        path: GenieCloakPath,
        target: GenieTarget,
    ) -> GenieWin32Command {
        match (path, target) {
            (GenieCloakPath::LayeredAlpha, GenieTarget::Minimized) => {
                GenieWin32Command::PathASettleMinimized
            }
            (GenieCloakPath::LayeredAlpha, GenieTarget::Restored) => {
                GenieWin32Command::PathASettleRestored
            }
            (GenieCloakPath::Uncloakable, GenieTarget::Minimized) => {
                GenieWin32Command::PathBSettleMinimized
            }
            (GenieCloakPath::Uncloakable, GenieTarget::Restored) => {
                GenieWin32Command::PathBSettleRestored
            }
        }
    }

    #[inline]
    pub const fn path(&self) -> GenieCloakPath {
        self.path
    }

    #[inline]
    pub const fn flags(&self) -> GenieHandoffFlags {
        self.flags
    }

    #[inline]
    pub fn set_iconic(&mut self, is_iconic: bool) {
        self.flags.is_iconic = is_iconic;
    }

    #[inline]
    pub fn set_restore_committed(&mut self, committed: bool) {
        self.flags.restore_committed = committed;
    }

    #[inline]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    pub const fn deferred(&self) -> Option<GenieDeferredCommand> {
        self.deferred
    }

    fn rearm(&mut self, generation: u64, target: GenieTarget) {
        self.generation = generation;
        self.flags.restore_committed = false;
        self.deferred = Some(GenieDeferredCommand::new(
            generation,
            Self::finalize_command_for(self.path, target),
        ));
    }

    fn apply(&mut self, command: GenieWin32Command) {
        if command.may_minimize() {
            self.flags.is_iconic = true;
            self.flags.restore_committed = false;
        } else if command.may_restore() {
            self.flags.is_iconic = false;
            self.flags.restore_committed = true;
        }
    }

    /// Session start (before Frame 0).
    ///
    /// Only pre-cloaks already-iconic windows (`self.flags.is_iconic == true`, i.e. restores
    /// starting from the Dock). A live non-iconic window MUST remain visible until the Genie
    /// overlay's Frame 0 has been drawn, shown, and DWM-flushed; cloaking it before Frame 0
    /// exposes the desktop wallpaper for 1–3 frames.
    pub fn on_session_start(&mut self) -> Vec<GenieWin32Command> {
        match self.path {
            GenieCloakPath::LayeredAlpha if self.flags.is_iconic => {
                vec![GenieWin32Command::CloakWindow]
            }
            GenieCloakPath::LayeredAlpha | GenieCloakPath::Uncloakable => Vec::new(),
        }
    }

    /// Right after Frame 0 is visibly composed on screen: hides/cloaks a visible primary window
    /// underneath the opaque Frame-0 overlay (Path A cloaks at `LWA_ALPHA = 1`; Path B minimizes
    /// directly).
    pub fn on_after_frame0(&mut self, target: GenieTarget, u: f32) -> Vec<GenieWin32Command> {
        if self.flags.is_iconic {
            return Vec::new();
        }
        match self.path {
            GenieCloakPath::LayeredAlpha => vec![GenieWin32Command::CloakWindow],
            GenieCloakPath::Uncloakable
                if target == GenieTarget::Minimized && u <= GENIE_SETTLE_EPS_U =>
            {
                self.apply(GenieWin32Command::MinimizePrimaryNow);
                vec![GenieWin32Command::MinimizePrimaryNow]
            }
            GenieCloakPath::Uncloakable => Vec::new(),
        }
    }

    /// Falls back from `LayeredAlpha` to `Uncloakable` when runtime cloaking is rejected in
    /// [`Self::on_after_frame0`] (e.g. UIPI / `UpdateLayeredWindow`), updating any pending
    /// deferred settle command to `PathB*`.
    pub fn downgrade_to_uncloakable(&mut self, target: GenieTarget) {
        if self.path == GenieCloakPath::Uncloakable {
            return;
        }
        self.path = GenieCloakPath::Uncloakable;
        if self.deferred.is_some() {
            self.deferred = Some(GenieDeferredCommand::new(
                self.generation,
                Self::finalize_command_for(GenieCloakPath::Uncloakable, target),
            ));
        }
    }

    /// Per-frame planning over an integrated tick. prev_phase detects a cancelled HandoffHold.
    pub fn on_tick(&mut self, tick: &GenieTick, prev_phase: GeniePhase) -> Vec<GenieWin32Command> {
        let mut out = Vec::new();
        if matches!(prev_phase, GeniePhase::HandoffHold { .. })
            && self.path == GenieCloakPath::Uncloakable
            && !self.flags.is_iconic
        {
            self.apply(GenieWin32Command::MinimizePrimaryLeavingHold);
            out.push(GenieWin32Command::MinimizePrimaryLeavingHold);
        }
        if tick.generation != self.generation {
            self.rearm(tick.generation, tick.target);
        }
        if self.path == GenieCloakPath::LayeredAlpha
            && tick.target == GenieTarget::Restored
            && !self.flags.restore_committed
            && self.flags.is_iconic
            && tick.u <= GENIE_RESTORE_COMMIT_U
        {
            self.apply(GenieWin32Command::CommitRestore);
            out.push(GenieWin32Command::CommitRestore);
        }
        if tick.converged
            && let Some(deferred) = self.deferred.take()
            && let Some(command) = deferred.resolve(tick.generation)
        {
            self.apply(command);
            out.push(command);
        }
        out
    }

    /// Re-arms the deferred finalize after a finalize already executed but the generation moved on
    /// during its blocking Win32 work (the sheet keeps flying toward the new target).
    pub fn on_reopened(&mut self, generation: u64, target: GenieTarget, is_iconic_now: bool) {
        self.flags.is_iconic = is_iconic_now;
        self.rearm(generation, target);
    }
}
