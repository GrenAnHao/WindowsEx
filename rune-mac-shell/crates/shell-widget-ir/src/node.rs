use serde::{Deserialize, Serialize};

use crate::size::WidgetSize;
use crate::style::{CrossAlign, FontRole, SemanticRole, WidgetBackground, WidgetCategory, sanitize_f32, truncate_utf8_in_place};
use crate::symbols::SfSymbol;

/// Generation-tagged host-dispatched callback handle preventing stale clicks after hot reload.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct CallbackToken { pub instance_id: u64, pub generation: u64, pub slot_id: String }

impl CallbackToken {
    pub fn new(instance_id: u64, generation: u64, slot_id: impl Into<String>) -> Self {
        Self { instance_id, generation, slot_id: slot_id.into() }
    }
}

/// Deterministic keyed declarative UI node produced by sandboxed widget scripts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyedWidgetNode { pub key: String, pub node: WidgetNode }

impl KeyedWidgetNode {
    pub fn new(key: impl Into<String>, node: WidgetNode) -> Self { Self { key: key.into(), node } }
}

pub const MEDIA_ARTWORK_PHOTO_KEY: &str = "media://now_playing_artwork";
/// Sentinel `WidgetNode::Text::max_lines` value enabling single-line overflow marquee scrolling.
pub const TEXT_MAX_LINES_MARQUEE: u8 = 0;

/// Restricted Apple HIG-safe widget node tree (intentionally omits `ScrollView` & `TextInput`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WidgetNode {
    Column { gap_dip: f32, padding_dip: f32, align: CrossAlign, children: Vec<KeyedWidgetNode> },
    Row { gap_dip: f32, padding_dip: f32, align: CrossAlign, children: Vec<KeyedWidgetNode> },
    ZStack { children: Vec<KeyedWidgetNode> },
    Spacer { min_dip: f32 },
    CardSection { radius_dip: f32, padding_dip: f32, role: SemanticRole, child: Box<KeyedWidgetNode> },
    Text { value: String, font: FontRole, size_dip: f32, bold: bool, tabular_nums: bool, max_lines: u8, role: SemanticRole },
    Icon { symbol: SfSymbol, size_dip: f32, role: SemanticRole },
    Image { source: String, width_dip: f32, height_dip: f32, radius_dip: f32, fallback_icon: Option<SfSymbol> },
    Button { label: String, icon: Option<SfSymbol>, token: CallbackToken, min_width_dip: f32, min_height_dip: f32, role: SemanticRole, pill: bool },
    Toggle { label: String, checked: bool, token: CallbackToken },
    NotePad {
        text: String, placeholder: String, slot_id: String, font_size_dip: f32, min_height_dip: f32, role: SemanticRole,
        #[serde(default)] title: String, #[serde(default)] compact: bool,
        #[serde(default)] show_copy: bool, #[serde(default)] show_clear: bool, #[serde(default)] copied: bool,
        #[serde(default)] copy_token: Option<CallbackToken>, #[serde(default)] clear_token: Option<CallbackToken>,
    },
    ProgressRing { value_01: f32, diameter_dip: f32, stroke_dip: f32, role: SemanticRole, center_label: Option<String>, center_icon: Option<SfSymbol> },
    LinearGauge { value_01: f32, height_dip: f32, role: SemanticRole },
    Sparkline { points: Vec<f32>, height_dip: f32, role: SemanticRole, show_area: bool },
    BarChart { values: Vec<f32>, labels: Vec<String>, height_dip: f32, role: SemanticRole },
    AnalogClock {
        hour: u8, minute: u8, second: u8, diameter_dip: f32, show_seconds: bool,
        #[serde(default)] dial_style: String, #[serde(default = "default_true")] sweep_seconds: bool,
        #[serde(default = "default_true")] live: bool,
    },
    CalendarGrid { year: u16, month: u8, today: u8, first_weekday_sun0: u8, days_in_month: u8, compact: bool },
    TempRangeBar { low_01: f32, high_01: f32, current_01: Option<f32> },
    Badge { text: String, icon: Option<SfSymbol>, role: SemanticRole },
    Divider,
    Skeleton { width_dip: Option<f32>, height_dip: f32, radius_dip: f32 },
}

const fn default_true() -> bool { true }

/// Static capabilities & metadata declared by a widget script's `pub fn manifest()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetManifest {
    pub id: String, pub name: String, pub description: String, pub author: String,
    pub category: WidgetCategory, pub accent_rgb: [u8; 3], pub icon: SfSymbol,
    pub supported_sizes: Vec<WidgetSize>, pub permissions: Vec<String>,
    pub allow_domains: Vec<String>, pub default_refresh_secs: u64,
}

impl Default for WidgetManifest {
    fn default() -> Self {
        Self {
            id: "unknown".into(), name: "Widget".into(), description: String::new(), author: "rune-mac-shell".into(),
            category: WidgetCategory::Utilities, accent_rgb: [0, 122, 255], icon: SfSymbol::Sparkles,
            supported_sizes: vec![WidgetSize::Small, WidgetSize::Medium], permissions: Vec::new(),
            allow_domains: Vec::new(), default_refresh_secs: 60,
        }
    }
}

pub const MAX_WIDGET_IR_DEPTH: usize = 24;
pub const MAX_WIDGET_IR_TOTAL_NODES: usize = 512;
pub const MAX_WIDGET_CHILDREN_PER_CONTAINER: usize = 64;
pub const MAX_WIDGET_CHART_ITEMS: usize = 256;
pub const MAX_WIDGET_STRING_BYTES: usize = 4096;

/// Complete declarative render output produced by a sandboxed widget evaluation pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetTree {
    pub manifest_id: String, pub size: WidgetSize, pub background: WidgetBackground, pub root: KeyedWidgetNode,
    pub next_refresh_secs: u64, pub smart_relevance_score: f32, pub skeleton_loading: bool,
}

impl WidgetTree {
    /// Sanitizes the entire [`WidgetTree`] in-place, clamping non-finite floats and bounding depth/node budget.
    pub fn sanitize(&mut self) {
        truncate_utf8_in_place(&mut self.manifest_id, 256);
        self.background.sanitize();
        self.next_refresh_secs = self.next_refresh_secs.clamp(1, 86_400);
        self.smart_relevance_score = sanitize_f32(self.smart_relevance_score, 0.5, 0.0, 1.0);
        let mut remaining = MAX_WIDGET_IR_TOTAL_NODES;
        self.root.sanitize_with_budget(0, &mut remaining);
    }
}

impl KeyedWidgetNode {
    /// Sanitizes this keyed node and its descendants within `remaining` total node budget.
    pub fn sanitize_with_budget(&mut self, depth: usize, remaining: &mut usize) {
        truncate_utf8_in_place(&mut self.key, 256);
        if *remaining == 0 || depth > MAX_WIDGET_IR_DEPTH { self.node = WidgetNode::Divider; return; }
        *remaining -= 1;
        self.node.sanitize_in_place(depth, remaining);
    }
}

const fn max_days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 => if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) { 29 } else { 28 },
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl WidgetNode {
    fn sanitize_in_place(&mut self, depth: usize, remaining: &mut usize) {
        match self {
            Self::Column { gap_dip, padding_dip, children, .. } | Self::Row { gap_dip, padding_dip, children, .. } => {
                *gap_dip = sanitize_f32(*gap_dip, 6.0, 0.0, 256.0);
                *padding_dip = sanitize_f32(*padding_dip, 0.0, 0.0, 256.0);
                sanitize_children_vec(children, depth, remaining);
            }
            Self::ZStack { children } => sanitize_children_vec(children, depth, remaining),
            Self::Spacer { min_dip } => *min_dip = sanitize_f32(*min_dip, 0.0, 0.0, 1024.0),
            Self::CardSection { radius_dip, padding_dip, child, .. } => {
                if *remaining == 0 || depth >= MAX_WIDGET_IR_DEPTH { *self = Self::Divider; return; }
                *radius_dip = sanitize_f32(*radius_dip, 8.0, 0.0, 48.0);
                *padding_dip = sanitize_f32(*padding_dip, 8.0, 0.0, 64.0);
                child.sanitize_with_budget(depth + 1, remaining);
            }
            Self::Text { value, font, size_dip, max_lines, .. } => {
                truncate_utf8_in_place(value, MAX_WIDGET_STRING_BYTES);
                *size_dip = sanitize_f32(*size_dip, font.default_size_dip(), 11.0, 96.0);
                if *max_lines != TEXT_MAX_LINES_MARQUEE { *max_lines = (*max_lines).clamp(1, 6); }
            }
            Self::Icon { size_dip, .. } => *size_dip = sanitize_f32(*size_dip, 16.0, 10.0, 64.0),
            Self::Image { source, width_dip, height_dip, radius_dip, .. } => {
                truncate_utf8_in_place(source, 512);
                *width_dip = sanitize_f32(*width_dip, 40.0, 16.0, 256.0);
                *height_dip = sanitize_f32(*height_dip, 40.0, 16.0, 256.0);
                *radius_dip = sanitize_f32(*radius_dip, 8.0, 0.0, 48.0);
            }
            Self::Button { label, token, min_width_dip, min_height_dip, .. } => {
                truncate_utf8_in_place(label, MAX_WIDGET_STRING_BYTES);
                truncate_utf8_in_place(&mut token.slot_id, 256);
                *min_width_dip = sanitize_f32(*min_width_dip, 28.0, 24.0, 512.0);
                *min_height_dip = sanitize_f32(*min_height_dip, 28.0, 24.0, 256.0);
            }
            Self::Toggle { label, token, .. } => {
                truncate_utf8_in_place(label, MAX_WIDGET_STRING_BYTES);
                truncate_utf8_in_place(&mut token.slot_id, 256);
            }
            Self::NotePad { text, placeholder, slot_id, font_size_dip, min_height_dip, title, copy_token, clear_token, .. } => {
                truncate_utf8_in_place(text, MAX_WIDGET_STRING_BYTES);
                truncate_utf8_in_place(placeholder, 256);
                truncate_utf8_in_place(slot_id, 128);
                truncate_utf8_in_place(title, 128);
                if let Some(tok) = copy_token { truncate_utf8_in_place(&mut tok.slot_id, 256); }
                if let Some(tok) = clear_token { truncate_utf8_in_place(&mut tok.slot_id, 256); }
                *font_size_dip = sanitize_f32(*font_size_dip, 12.5, 11.0, 24.0);
                *min_height_dip = sanitize_f32(*min_height_dip, 72.0, 36.0, 280.0);
            }
            Self::ProgressRing { value_01, diameter_dip, stroke_dip, center_label, .. } => {
                *value_01 = sanitize_f32(*value_01, 0.0, 0.0, 1.0);
                *diameter_dip = sanitize_f32(*diameter_dip, 44.0, 20.0, 240.0);
                *stroke_dip = sanitize_f32(*stroke_dip, 4.5, 2.0, 24.0);
                if let Some(lbl) = center_label { truncate_utf8_in_place(lbl, MAX_WIDGET_STRING_BYTES); }
            }
            Self::LinearGauge { value_01, height_dip, .. } => {
                *value_01 = sanitize_f32(*value_01, 0.0, 0.0, 1.0);
                *height_dip = sanitize_f32(*height_dip, 6.0, 3.0, 24.0);
            }
            Self::Sparkline { points, height_dip, .. } => {
                points.truncate(MAX_WIDGET_CHART_ITEMS);
                for p in points { *p = sanitize_f32(*p, 0.0, -1.0e6, 1.0e6); }
                *height_dip = sanitize_f32(*height_dip, 44.0, 16.0, 160.0);
            }
            Self::BarChart { values, labels, height_dip, .. } => {
                values.truncate(MAX_WIDGET_CHART_ITEMS);
                for v in values { *v = sanitize_f32(*v, 0.0, -1.0e6, 1.0e6); }
                labels.truncate(MAX_WIDGET_CHART_ITEMS);
                for l in labels { truncate_utf8_in_place(l, 256); }
                *height_dip = sanitize_f32(*height_dip, 48.0, 18.0, 160.0);
            }
            Self::AnalogClock { hour, minute, second, diameter_dip, dial_style, .. } => {
                *hour %= 24; *minute %= 60; *second %= 60;
                *diameter_dip = sanitize_f32(*diameter_dip, 96.0, 36.0, 260.0);
                truncate_utf8_in_place(dial_style, 64);
            }
            Self::CalendarGrid { year, month, today, first_weekday_sun0, days_in_month, .. } => {
                *year = (*year).clamp(1970, 2100);
                *month = (*month).clamp(1, 12);
                *days_in_month = (*days_in_month).clamp(28, max_days_in_month(*year, *month));
                *today = (*today).min(*days_in_month);
                *first_weekday_sun0 %= 7;
            }
            Self::TempRangeBar { low_01, high_01, current_01 } => {
                *low_01 = sanitize_f32(*low_01, 0.2, 0.0, 1.0);
                *high_01 = sanitize_f32(*high_01, 0.8, *low_01, 1.0);
                if let Some(cur) = current_01 { *cur = sanitize_f32(*cur, *low_01, 0.0, 1.0); }
            }
            Self::Badge { text, .. } => truncate_utf8_in_place(text, MAX_WIDGET_STRING_BYTES),
            Self::Skeleton { width_dip, height_dip, radius_dip } => {
                if let Some(w) = width_dip { *w = sanitize_f32(*w, 48.0, 12.0, 1024.0); }
                *height_dip = sanitize_f32(*height_dip, 14.0, 4.0, 256.0);
                *radius_dip = sanitize_f32(*radius_dip, 6.0, 0.0, 48.0);
            }
            Self::Divider => {}
        }
    }
}

fn sanitize_children_vec(children: &mut Vec<KeyedWidgetNode>, depth: usize, remaining: &mut usize) {
    children.truncate(MAX_WIDGET_CHILDREN_PER_CONTAINER);
    let mut kept = 0usize;
    for child in children.iter_mut() {
        if *remaining == 0 { break; }
        child.sanitize_with_budget(depth + 1, remaining);
        kept += 1;
    }
    children.truncate(kept);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_scrubs_nan_infinity_and_oversized_payloads() {
        let mut tree = WidgetTree {
            manifest_id: "demo".into(), size: WidgetSize::Medium,
            background: WidgetBackground::PhotoPalette { theme_id: "sunset".into(), scrim_alpha: f32::NAN },
            root: KeyedWidgetNode::new("root", WidgetNode::Column {
                gap_dip: f32::INFINITY, padding_dip: f32::NEG_INFINITY, align: CrossAlign::Start,
                children: vec![
                    KeyedWidgetNode::new("tb", WidgetNode::TempRangeBar { low_01: f32::NAN, high_01: f32::NAN, current_01: Some(f32::INFINITY) }),
                    KeyedWidgetNode::new("sp", WidgetNode::Sparkline { points: vec![f32::NAN; 600], height_dip: f32::NAN, role: SemanticRole::Accent, show_area: true }),
                    KeyedWidgetNode::new("img", WidgetNode::Image { source: "x".repeat(900), width_dip: f32::INFINITY, height_dip: 4.0, radius_dip: f32::NAN, fallback_icon: Some(SfSymbol::MusicNote) }),
                    KeyedWidgetNode::new("mq", WidgetNode::Text { value: "marquee".into(), font: FontRole::Headline, size_dip: 15.0, bold: true, tabular_nums: false, max_lines: TEXT_MAX_LINES_MARQUEE, role: SemanticRole::OnColor }),
                ],
            }),
            next_refresh_secs: 0, smart_relevance_score: f32::NAN, skeleton_loading: false,
        };
        tree.sanitize();
        assert!(tree.smart_relevance_score.is_finite() && tree.next_refresh_secs == 1);
        let WidgetNode::Column { gap_dip, padding_dip, children, .. } = &tree.root.node else { panic!("col"); };
        assert!(gap_dip.is_finite() && padding_dip.is_finite());
        let WidgetNode::TempRangeBar { low_01, high_01, current_01 } = &children[0].node else { panic!("tb"); };
        assert!(low_01.is_finite() && high_01.is_finite() && low_01 <= high_01 && current_01.is_some_and(f32::is_finite));
        let WidgetNode::Sparkline { points, height_dip, .. } = &children[1].node else { panic!("sp"); };
        assert_eq!(points.len(), MAX_WIDGET_CHART_ITEMS);
        assert!(points.iter().all(|p| p.is_finite()) && height_dip.is_finite());
        let WidgetNode::Image { source, width_dip, height_dip, radius_dip, .. } = &children[2].node else { panic!("img"); };
        assert!(source.len() <= 512 && width_dip.is_finite() && *width_dip >= 16.0 && *height_dip == 16.0 && radius_dip.is_finite() && *radius_dip >= 0.0);
        assert!(matches!(children[3].node, WidgetNode::Text { max_lines: TEXT_MAX_LINES_MARQUEE, .. }));
    }

    #[test]
    fn sanitize_blocks_feb_31_and_card_section_budget_overrun() {
        let mut cal = WidgetTree {
            manifest_id: "cal".into(), size: WidgetSize::Small, background: WidgetBackground::SystemGlass,
            root: KeyedWidgetNode::new("c", WidgetNode::CalendarGrid { year: 2025, month: 2, today: 31, first_weekday_sun0: 6, days_in_month: 31, compact: true }),
            next_refresh_secs: 60, smart_relevance_score: 0.5, skeleton_loading: false,
        };
        cal.sanitize();
        assert!(matches!(cal.root.node, WidgetNode::CalendarGrid { days_in_month: 28, today: 28, .. }));
        let mut sec = KeyedWidgetNode::new("s", WidgetNode::CardSection {
            radius_dip: 8.0, padding_dip: 8.0, role: SemanticRole::PlatterFill, child: Box::new(KeyedWidgetNode::new("leaf", WidgetNode::Divider)),
        });
        let mut rem = 1;
        sec.sanitize_with_budget(0, &mut rem);
        assert_eq!(rem, 0);
        assert!(matches!(sec.node, WidgetNode::Divider));
    }
}
