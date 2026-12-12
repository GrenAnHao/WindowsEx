//! macOS 27.0.2 `MacDisclosureButton` and `MacDisclosureGroup`.
//!
//! Aligned 1:1 with Apple `macOS 27 (Community)` Figma `Disclosure Button` (`121:12049`,
//! `4346:6468..4346:6485`) and `_Control BG/Bordered` (`473:317`):
//! - Square `Global/Height × Global/Height` (`16/20/24/28/36`) with `Disclosure/Radius`
//!   (`4/5/6/1000/1000`, full circle at Large/XL), zero stroke in normal mode.
//! - Official `MacIcon::CHEVRON_DOWN` (`U+100188`, `0°`) <-> `MacIcon::CHEVRON_UP` (`U+100187`,
//!   `180°` smooth rotation via `SPRING_DISCLOSURE`), exact per-size `DISCLOSURE_FONT_SIZE`
//!   (`10/10/13/13/13`, Bold 700 filled bezier).
//! - `ContentArea` uses `_Control BG/Bordered` (`0.08/0.16/0.04` Light, `0.07/0.16/0.04` Dark).
//! - `OverGlass` uses blur-free `_Control BG/Bordered` dual vibrant blend (`OVERLAY` +
//!   `LINEAR_BURN`/`LINEAR_DODGE`, ZERO `apply_liquid_glass` / ZERO `backdrop_blur` to avoid
//!   muddy glass-on-glass), falling back to a `>= 0.95` opaque matte under `reduce_transparency`.

use std::f32::consts::PI;

use rune::{Color, El, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{apply_control_bg, apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{
    GLASS_PRESS_BUTTON_SCALE, MacMotion, SPRING_DISCLOSURE, apply_glass_press_energize,
};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, blend_srgb_over};
use crate::tokens::sizes::{ControlSize, DISCLOSURE_FONT_SIZE, DISCLOSURE_RADIUS, GLOBAL_HEIGHT};
use crate::tokens::typography::MacTypography;

use super::{ControlActs, effective_state, resolved_theme};

/// Official macOS 27 rounded-rect/circular disclosure toggle button (`ContentArea` & `OverGlass`).
pub struct MacDisclosureButton {
    expanded: bool,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacDisclosureButton {
    pub fn new(expanded: bool) -> Self {
        Self {
            expanded,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            acts: ControlActs::default(),
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = DISCLOSURE_RADIUS.for_size(sz);
        // Official `Disclosure/Font Size` (`483:4996`): exact `10 / 10 / 13 / 13 / 13` DIP.
        let glyph_size = DISCLOSURE_FONT_SIZE.for_size(sz);
        let motion = MacMotion::resolve(SPRING_DISCLOSURE, eff_theme.reduce_motion);

        let mut base = if self.label.is_some() {
            row().w_fit().h(h).px(8.0).gap(5.0).center_y()
        } else {
            el().size(h, h).center()
        };
        base = base
            .role("button")
            .expanded(self.expanded)
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius)
            .token_motion(motion);

        if let Some(k) = self.key {
            base = base.key(k);
        }

        let spec = eff_theme.control_bg(
            ControlBgRole::Bordered,
            eff_state,
            false,
            self.window_active,
        );
        let fg = spec.fg;

        // `OverGlass` (`473:317`): blur-free dual vibrant blend (`OVERLAY` + `LINEAR_BURN/DODGE`)
        // — NEVER `apply_liquid_glass` (eliminates muddy glass-on-glass artifacts).
        // Under `reduce_transparency`, pre-blends into a `>= 0.95` opaque matte with crisp border.
        let (mut styled, vibrant_l2) = if eff_theme.context == SurfaceContext::OverGlass {
            if eff_theme.reduce_transparency {
                let mut matte = eff_theme.window_bg();
                for layer in spec.blend_layers.into_iter().flatten() {
                    matte = blend_srgb_over(matte, layer.color, layer.blend);
                }
                let border = if eff_theme.dark {
                    Color::WHITE.alpha(if eff_theme.high_contrast { 0.45 } else { 0.22 })
                } else {
                    Color::BLACK.alpha(if eff_theme.high_contrast { 0.45 } else { 0.16 })
                };
                let mut node = base
                    .fill(matte.alpha(0.96))
                    .border(eff_theme.hairline_dip(), border);
                if eff_state == ControlState::Rest {
                    if spec.hover_overlay.a > 0.0 {
                        node = node.hover(spec.hover_overlay);
                    }
                    if spec.press_overlay.a > 0.0 {
                        node = node.press(spec.press_overlay);
                    }
                }
                if eff_state == ControlState::Focus {
                    node = apply_focus_ring_state(node, true, Some(radius), &eff_theme);
                }
                (node, None)
            } else {
                let mut node = base;
                if let Some(layer0) = spec.blend_layers[0] {
                    node = apply_vibrant_blend(node, &eff_theme, layer0.color, layer0.blend);
                }
                let overlay_child = spec.blend_layers[1].map(|layer1| {
                    apply_vibrant_blend(
                        el().key("bg-vibrant-l2")
                            .absolute(0.0, 0.0)
                            .w_full()
                            .h_full()
                            .radius(radius)
                            .continuous_corners()
                            .a11y_hidden(),
                        &eff_theme,
                        layer1.color,
                        layer1.blend,
                    )
                });
                if spec.border.a > 0.0 {
                    node = node.border(eff_theme.hairline_dip(), spec.border);
                }
                if eff_state == ControlState::Rest {
                    if spec.hover_overlay.a > 0.0 {
                        node = node.hover(spec.hover_overlay);
                    }
                    if spec.press_overlay.a > 0.0 {
                        node = node.press(spec.press_overlay);
                    }
                }
                if eff_state == ControlState::Focus {
                    node = apply_focus_ring_state(node, true, Some(radius), &eff_theme);
                }
                (node, overlay_child)
            }
        } else {
            let s = apply_control_bg(
                base,
                ControlBgRole::Bordered,
                eff_state,
                false,
                self.window_active,
                &eff_theme,
            );
            (s, None)
        };

        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(radius), &eff_theme);
            styled = apply_glass_press_energize(styled, GLASS_PRESS_BUTTON_SCALE, &eff_theme);
        }

        if let Some(l2) = vibrant_l2 {
            styled = styled.child(l2);
        }

        // Official `121:12049`: `Disclosed=False` -> `CHEVRON_DOWN` (`U+100188`, `0°`),
        // `Disclosed=True` -> `CHEVRON_UP` (`U+100187`, `180°` flip via `PI`).
        // Under `reduce_motion`, swaps directly to `CHEVRON_UP` with zero rotation;
        // otherwise smoothly rotates `CHEVRON_DOWN` by `0° <-> 180°` on `SPRING_DISCLOSURE`.
        let chevron = if eff_theme.reduce_motion {
            let ic = if self.expanded {
                &MacIcon::CHEVRON_UP
            } else {
                &MacIcon::CHEVRON_DOWN
            };
            icon(ic, glyph_size)
                .key("chevron")
                .color(fg)
                .a11y_hidden()
        } else {
            let rot = if self.expanded { PI } else { 0.0 };
            icon(&MacIcon::CHEVRON_DOWN, glyph_size)
                .key("chevron")
                .color(fg)
                .icon_rotation(rot)
                .token_motion(motion)
                .a11y_hidden()
        };

        styled = styled.child(chevron);

        if let Some(l) = self.label {
            styled = styled.label(l.clone()).child(
                text(l)
                    .key("label")
                    .font(MacTypography::control_label(sz, false))
                    .color(fg)
                    .a11y_hidden(),
            );
        } else {
            let fallback = if self.expanded {
                eff_theme.tr("Collapse", "收起")
            } else {
                eff_theme.tr("Expand", "展开")
            };
            styled = styled.label(fallback);
        }

        self.acts.apply(styled, enabled)
    }
}

/// Collapsible section with macOS 27 rounded-rect disclosure trigger and expandable content body.
pub struct MacDisclosureGroup {
    title: String,
    expanded: bool,
    fill_width: bool,
    trailing: Option<El>,
    children: Vec<El>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacDisclosureGroup {
    pub fn new(title: impl Into<String>, expanded: bool) -> Self {
        Self {
            title: title.into(),
            expanded,
            fill_width: true,
            trailing: None,
            children: Vec::new(),
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            acts: ControlActs::default(),
        }
    }

    /// Controls whether the disclosure group stretches across its parent (`true`, default) or hugs
    /// its header/content width (`false`).
    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let mut btn = MacDisclosureButton::new(self.expanded)
            .key("disclosure-btn")
            .size(sz)
            .context(eff_theme.context)
            .state(eff_state)
            .disabled(!enabled)
            .window_active(self.window_active);
        btn.acts = self.acts.clone();

        let title_style = MacTypography::control_label(sz, true);
        let title_fg = if enabled {
            palette.label_primary
        } else {
            palette.label_tertiary
        };

        let mut header = row()
            .key("header")
            .gap(8.0)
            .center_y();
        header = if self.fill_width {
            header.w_full()
        } else {
            header.w_fit()
        };
        let mut title_el = text(self.title.clone())
            .key("title")
            .font(title_style)
            .color(title_fg)
            .truncate();
        if self.fill_width {
            title_el = title_el.grow(1.0).shrink();
        }
        header = header.child(btn.build(&eff_theme)).child(title_el);

        if let Some(tr) = self.trailing {
            header = header.child(tr);
        }

        let mut root = col().role("group").gap(8.0).child(header);
        root = if self.fill_width {
            root.w_full()
        } else {
            root.w_fit()
        };
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if self.expanded && !self.children.is_empty() {
            root = root.child(
                col()
                    .key("content")
                    .role("region")
                    .label(self.title)
                    .w_full()
                    .pl(GLOBAL_HEIGHT.for_size(sz) + 8.0)
                    .gap(6.0)
                    .children(self.children),
            );
        }

        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[derive(Default)]
    struct App {
        open: bool,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn disclosure_button_and_group_toggle_content_and_support_over_glass() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark().over_glass();
            MacDisclosureGroup::new("Advanced Options", s.open)
                .key("grp")
                .on_toggle(|s: &mut App| s.open = !s.open)
                .child(text("Detail line").key("detail"))
                .build(&th)
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 200.0), Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(
            rt.elements()
                .iter()
                .all(|e| e.key.as_deref() != Some("detail"))
        );
        // OverGlass mounts the second vibrant blend child (`LINEAR_DODGE`) without Liquid Glass blur.
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("bg-vibrant-l2"))
        );

        let br = rect_of(&rt, "disclosure-btn");
        assert_eq!((br[2], br[3]), (24.0, 24.0));
        // Exact per-size chevron glyph size (`13.0` at Medium, not `14.0`).
        let chev = rect_of(&rt, "chevron");
        assert_eq!((chev[2], chev[3]), (13.0, 13.0));

        rt.pointer_down(br[0] + br[2] * 0.5, br[1] + br[3] * 0.5);
        rt.pointer_up(br[0] + br[2] * 0.5, br[1] + br[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("detail"))
        );
    }

    #[test]
    fn disclosure_exact_glyph_sizes_and_reduce_transparency_matte() {
        fn view(_: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light()
                .over_glass()
                .with_reduce_transparency(true)
                .with_reduce_motion(true);
            let mut r = row().gap(8.0);
            for sz in ControlSize::ALL {
                r = r.child(
                    MacDisclosureButton::new(true)
                        .key(format!("disc-{}", sz.mode_name()))
                        .size(sz)
                        .build(&th),
                );
            }
            r
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 80.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Under Reduce Transparency, no dual vibrant backdrop child is emitted.
        assert!(
            rt.elements()
                .iter()
                .all(|e| e.key.as_deref() != Some("bg-vibrant-l2"))
        );
        let expected = [
            ("disc-Mini", 16.0),
            ("disc-Small", 20.0),
            ("disc-Medium", 24.0),
            ("disc-Large", 28.0),
            ("disc-XL", 36.0),
        ];
        for (k, dim) in expected {
            let r = rect_of(&rt, k);
            assert_eq!((r[2], r[3]), (dim, dim), "{k}");
        }
    }
}
