use serde::{Deserialize, Serialize};

use crate::size::{WidgetRenderMode, WidgetSize};

/// Severity classification for Dev Mode logs and diagnostic entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WidgetDiagnosticLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// Structured compile diagnostic extracted from `rune::Diagnostics` with source context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetCompileError {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub snippet_lines: Vec<(u32, String)>,
}

/// Single runtime call stack frame reconstructed via `Unit::debug_info()` in Dev Mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackFrame {
    pub function: String,
    pub file: String,
    pub line: u32,
    pub col: u32,
}

/// Bounded sandbox trap reason surfaced when a widget script fails at runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrapKind {
    BudgetExceeded,
    AllocLimitExceeded,
    RuntimeError,
    InvalidIr,
    PermissionDenied,
}

impl TrapKind {
    /// Short badge label shown in Dev Mode card status pills and inline fault cards.
    pub const fn badge_tag(self) -> &'static str {
        match self {
            Self::BudgetExceeded => "TRAP BUDGET",
            Self::AllocLimitExceeded => "TRAP MEM",
            Self::RuntimeError => "TRAP ERR",
            Self::InvalidIr => "TRAP IR",
            Self::PermissionDenied => "TRAP PERM",
        }
    }
}

/// Captured runtime trap with VM call stack and resource consumption counters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetRuntimeTrap {
    pub kind: TrapKind,
    pub message: String,
    pub frames: Vec<StackFrame>,
    pub ops_used: usize,
    pub heap_bytes: usize,
}

/// Six automated Apple HIG UI layout and legibility diagnostic rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UiAuditKind {
    TextCut,
    SubMinFont,
    SafeMargin,
    SmallHitTarget,
    ForbiddenEmoji,
    LowContrast,
}

impl UiAuditKind {
    /// Stable diagnostic code printed in CLI JSON reports and Dev Inspector lists.
    pub const fn code(self) -> &'static str {
        match self {
            Self::TextCut => "text_cut",
            Self::SubMinFont => "sub_min_font",
            Self::SafeMargin => "safe_margin",
            Self::SmallHitTarget => "small_hit_target",
            Self::ForbiddenEmoji => "forbidden_emoji",
            Self::LowContrast => "low_contrast",
        }
    }
}

/// Concrete HIG audit finding tied to a node key and desktop card rectangle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiAuditIssue {
    pub kind: UiAuditKind,
    pub node_key: String,
    pub rect_dip: [f32; 4],
    pub message: String,
    pub measured: f32,
    pub threshold: f32,
}

/// Timestamped entry inside a widget's 200-entry Dev Mode circular log buffer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetLogEntry {
    pub timestamp_ms: u64,
    pub level: WidgetDiagnosticLevel,
    pub source: String,
    pub message: String,
}

/// Aggregate health status badge displayed on each widget card in Dev Mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WidgetHealthState {
    Ok { render_us: u64 },
    UiWarn { count: usize, render_us: u64 },
    CompileError(Vec<WidgetCompileError>),
    RuntimeTrap(WidgetRuntimeTrap),
}

/// Temporary Dev Mode overrides applied without mutating saved layout preferences.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WidgetDevOverride {
    pub render_mode: Option<WidgetRenderMode>,
    pub size: Option<WidgetSize>,
    pub force_skeleton: bool,
}

/// Interactive fault/layout stress injections triggered from Dev Inspector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WidgetStressKind {
    TextCutOverflow,
    InfiniteLoopBudget,
}

/// Actions sent from the UI/Inspector to `DesktopWidgetsController` / `widget-worker`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WidgetDevAction {
    ReloadScript(u64),
    SingleStepTick(u64),
    ClearKv(String),
    ToggleWireframe,
    SetOverride {
        instance_id: u64,
        override_cfg: WidgetDevOverride,
    },
    InjectStress {
        instance_id: u64,
        kind: WidgetStressKind,
    },
    FlashAuditRect {
        instance_id: u64,
        rect_dip: [f32; 4],
    },
}

/// Full per-instance diagnostic snapshot consumed by `WidgetDevInspector`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetDevSnapshot {
    pub instance_id: u64,
    pub widget_id: String,
    pub script_path: String,
    pub generation: u64,
    pub health: WidgetHealthState,
    pub ui_issues: Vec<UiAuditIssue>,
    pub logs: Vec<WidgetLogEntry>,
    pub kv_bytes: usize,
    pub active_override: WidgetDevOverride,
}

/// Machine-readable report emitted by headless `--widget-audit <inspect|matrix|sim>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetAuditReport {
    pub script: String,
    pub size: WidgetSize,
    pub mode: WidgetRenderMode,
    pub dark: bool,
    pub reduce_transparency: bool,
    pub render_us: u64,
    pub compile_errors: Vec<WidgetCompileError>,
    pub runtime_trap: Option<WidgetRuntimeTrap>,
    pub ui_issues: Vec<UiAuditIssue>,
    pub element_count: usize,
    pub png_path: Option<String>,
    pub passed: bool,
}
