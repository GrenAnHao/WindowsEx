//! Phase A 1:1 Figma Official Slice vs Rune Live Render Alignment Hub.
//!
//! Replaces the old KPI dashboard completely: zero stat tiles, zero filler cards — opens
//! directly onto the live 1:1 pixel alignment bench for `Toggles (Switch)`, `Sliders & Dials`,
//! and `Segmented Controls` with `Side-by-Side`, `Onion-Skin (50%)`, and `Pixel Diff (×5)`
//! comparison modes plus the 2-pass `wgpu` Liquid Glass refraction sandbox.

use macos_kit::controls::MacSegmentedControl;
use macos_kit::ControlSize;
use rune::{El, col, row};

use crate::bench::{BenchKind, build_alignment_bench, build_refraction_sandbox};
use crate::stage::page_header;
use crate::state::{CompareMode, StudioPageId, StudioState};

/// Renders the primary Phase A 1:1 Figma vs Rune Alignment Bench page.
pub fn build(state: &StudioState) -> El {
    let theme = &state.theme;
    let active_kind = BenchKind::from_index(state.active_bench_idx);

    let header = page_header(StudioPageId::Overview, theme, state.backdrop, None);

    let bench_labels = [
        BenchKind::Switches.title(theme.language),
        BenchKind::Sliders.title(theme.language),
        BenchKind::Segmented.title(theme.language),
    ];
    let cmp_labels = [
        CompareMode::SideBySide.label(theme.language),
        CompareMode::OnionSkin.label(theme.language),
        CompareMode::PixelDiff.label(theme.language),
    ];

    let selector_bar = row()
        .key("overview-bench-toolbar")
        .w_full()
        .gaps(12.0, 8.0)
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            MacSegmentedControl::new(&bench_labels, Some(active_kind.index()))
                .key("overview-bench-kind-seg")
                .size(ControlSize::Medium)
                .on_select_tx(|s: &mut StudioState, idx, tx| {
                    s.active_bench_idx = idx.min(2);
                    s.set_widget_focus(None);
                    tx.blur();
                })
                .build(theme),
        )
        .child(
            MacSegmentedControl::new(&cmp_labels, Some(state.compare_mode.index()))
                .key("overview-compare-mode-seg")
                .size(ControlSize::Medium)
                .on_select_tx(|s: &mut StudioState, idx, tx| {
                    s.compare_mode = CompareMode::from_index(idx);
                    s.set_widget_focus(None);
                    tx.blur();
                })
                .build(theme),
        );

    let bench_card = build_alignment_bench(active_kind, state);
    let refraction_lab = build_refraction_sandbox(active_kind, state);

    col()
        .key("page-alignment-hub-root")
        .w_full()
        .gap(16.0)
        .child(header)
        .child(selector_bar)
        .child(bench_card)
        .child(refraction_lab)
}
