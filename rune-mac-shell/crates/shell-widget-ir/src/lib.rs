//! Pure declarative Intermediate Representation (IR) for `rune-mac-shell` desktop widgets.
//!
//! Strictly dependency-minimal (`serde` only, `#![forbid(unsafe_code)]`), isolating the
//! sandboxed `crates.io` `rune` VM (`shell-widgets`) from the UI renderer (`shell-ui`).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

pub mod diagnostics;
pub mod node;
pub mod size;
pub mod style;
pub mod symbols;

pub use diagnostics::{
    StackFrame, TrapKind, UiAuditIssue, UiAuditKind, WidgetAuditReport, WidgetCompileError,
    WidgetDevAction, WidgetDevOverride, WidgetDevSnapshot, WidgetDiagnosticLevel,
    WidgetHealthState, WidgetLogEntry, WidgetRuntimeTrap, WidgetStressKind,
};
pub use node::{CallbackToken, KeyedWidgetNode, WidgetManifest, WidgetNode, WidgetTree};
pub use size::{WidgetAppearancePolicy, WidgetRenderMode, WidgetSize};
pub use style::{CrossAlign, FontRole, SemanticRole, WidgetBackground, WidgetCategory};
pub use symbols::{SfSymbol, contains_forbidden_emoji};
