use serde::{Deserialize, Serialize};

use crate::size::WidgetSize;
use crate::style::{CrossAlign, FontRole, SemanticRole, WidgetBackground, WidgetCategory};
use crate::symbols::SfSymbol;

/// Generation-tagged host-dispatched callback handle preventing stale clicks after hot reload.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct CallbackToken {
    pub instance_id: u64,
    pub generation: u64,
    pub slot_id: String,
}

impl CallbackToken {
    /// Constructs a token binding a script action slot name to its runtime generation.
    pub fn new(instance_id: u64, generation: u64, slot_id: impl Into<String>) -> Self {
        Self {
            instance_id,
            generation,
            slot_id: slot_id.into(),
        }
    }
}

/// Deterministic keyed declarative UI node produced by sandboxed widget scripts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyedWidgetNode {
    pub key: String,
    pub node: WidgetNode,
}

impl KeyedWidgetNode {
    /// Creates a [`KeyedWidgetNode`] with a caller-supplied stable diffing key.
    pub fn new(key: impl Into<String>, node: WidgetNode) -> Self {
        Self {
            key: key.into(),
            node,
        }
    }
}

/// Restricted Apple HIG-safe widget node tree (intentionally omits `ScrollView` & `TextInput`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WidgetNode {
    Column {
        gap_dip: f32,
        padding_dip: f32,
        align: CrossAlign,
        children: Vec<KeyedWidgetNode>,
    },
    Row {
        gap_dip: f32,
        padding_dip: f32,
        align: CrossAlign,
        children: Vec<KeyedWidgetNode>,
    },
    ZStack {
        children: Vec<KeyedWidgetNode>,
    },
    Spacer {
        min_dip: f32,
    },
    CardSection {
        radius_dip: f32,
        padding_dip: f32,
        role: SemanticRole,
        child: Box<KeyedWidgetNode>,
    },
    Text {
        value: String,
        font: FontRole,
        size_dip: f32,
        bold: bool,
        tabular_nums: bool,
        max_lines: u8,
        role: SemanticRole,
    },
    Icon {
        symbol: SfSymbol,
        size_dip: f32,
        role: SemanticRole,
    },
    Button {
        label: String,
        icon: Option<SfSymbol>,
        token: CallbackToken,
        min_width_dip: f32,
        min_height_dip: f32,
        role: SemanticRole,
        pill: bool,
    },
    Toggle {
        label: String,
        checked: bool,
        token: CallbackToken,
    },
    ProgressRing {
        value_01: f32,
        diameter_dip: f32,
        stroke_dip: f32,
        role: SemanticRole,
        center_label: Option<String>,
        center_icon: Option<SfSymbol>,
    },
    LinearGauge {
        value_01: f32,
        height_dip: f32,
        role: SemanticRole,
    },
    Sparkline {
        points: Vec<f32>,
        height_dip: f32,
        role: SemanticRole,
        show_area: bool,
    },
    BarChart {
        values: Vec<f32>,
        labels: Vec<String>,
        height_dip: f32,
        role: SemanticRole,
    },
    AnalogClock {
        hour: u8,
        minute: u8,
        second: u8,
        diameter_dip: f32,
        show_seconds: bool,
        #[serde(default)]
        dial_style: String,
        #[serde(default = "default_true")]
        sweep_seconds: bool,
        #[serde(default = "default_true")]
        live: bool,
    },
    CalendarGrid {
        year: u16,
        month: u8,
        today: u8,
        first_weekday_sun0: u8,
        days_in_month: u8,
        compact: bool,
    },
    TempRangeBar {
        low_01: f32,
        high_01: f32,
        current_01: Option<f32>,
    },
    Badge {
        text: String,
        icon: Option<SfSymbol>,
        role: SemanticRole,
    },
    Divider,
    Skeleton {
        width_dip: Option<f32>,
        height_dip: f32,
        radius_dip: f32,
    },
}

fn default_true() -> bool {
    true
}

/// Static capabilities & metadata declared by a widget script's `pub fn manifest()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub category: WidgetCategory,
    pub accent_rgb: [u8; 3],
    pub icon: SfSymbol,
    pub supported_sizes: Vec<WidgetSize>,
    pub permissions: Vec<String>,
    pub allow_domains: Vec<String>,
    pub default_refresh_secs: u64,
}

impl Default for WidgetManifest {
    fn default() -> Self {
        Self {
            id: "unknown".to_string(),
            name: "Widget".to_string(),
            description: String::new(),
            author: "rune-mac-shell".to_string(),
            category: WidgetCategory::Utilities,
            accent_rgb: [0, 122, 255],
            icon: SfSymbol::Sparkles,
            supported_sizes: vec![WidgetSize::Small, WidgetSize::Medium],
            permissions: Vec::new(),
            allow_domains: Vec::new(),
            default_refresh_secs: 60,
        }
    }
}

/// Complete declarative render output produced by a sandboxed widget evaluation pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetTree {
    pub manifest_id: String,
    pub size: WidgetSize,
    pub background: WidgetBackground,
    pub root: KeyedWidgetNode,
    pub next_refresh_secs: u64,
    pub smart_relevance_score: f32,
    pub skeleton_loading: bool,
}
