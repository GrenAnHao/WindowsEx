//! Strongly typed [`WidgetId`], layout-driven [`AnchorRect`] / [`AnchorRegistry`], and
//! window-wide single-owner [`FocusManager`].

use std::collections::HashMap;
use std::fmt;

/// Strongly typed unique widget instance identifier used to isolate focus, popup menus,
/// anchor rectangles, and menu state across multiple live specimens on the same page.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WidgetId(String);

impl WidgetId {
    #[inline]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Derives a namespaced child identifier (`"{parent}::{suffix}"`).
    #[inline]
    pub fn child(&self, suffix: &str) -> Self {
        Self(format!("{}::{suffix}", self.0))
    }
}

impl fmt::Display for WidgetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for WidgetId {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for WidgetId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// Real window-space bounding box recorded from layout (`El::on_layout`), eliminating all
/// hardcoded `(x, y)` popup positioning.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnchorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl AnchorRect {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub const fn from_layout(rect: [f32; 4]) -> Self {
        Self {
            x: rect[0],
            y: rect[1],
            w: rect[2],
            h: rect[3],
        }
    }

    #[inline]
    pub const fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.w, self.h]
    }

    #[inline]
    pub const fn right(self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub const fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub const fn center_x(self) -> f32 {
        self.x + self.w * 0.5
    }

    #[inline]
    pub const fn center_y(self) -> f32 {
        self.y + self.h * 0.5
    }

    #[inline]
    pub fn contains_point(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    #[inline]
    pub fn approx_eq(self, other: Self, tol: f32) -> bool {
        (self.x - other.x).abs() <= tol
            && (self.y - other.y).abs() <= tol
            && (self.w - other.w).abs() <= tol
            && (self.h - other.h).abs() <= tol
    }
}

/// Registry mapping trigger [`WidgetId`]s to their live laid-out window-space [`AnchorRect`].
#[derive(Clone, Debug, Default)]
pub struct AnchorRegistry {
    rects: HashMap<WidgetId, AnchorRect>,
}

impl AnchorRegistry {
    #[inline]
    pub fn new() -> Self {
        Self {
            rects: HashMap::new(),
        }
    }

    /// Records a laid-out `[x, y, w, h]` rect for `id`. Returns `true` when changed by `> 0.25pt`.
    pub fn record(&mut self, id: impl Into<WidgetId>, rect: [f32; 4]) -> bool {
        let key = id.into();
        let next = AnchorRect::from_layout(rect);
        if let Some(prev) = self.rects.get(&key)
            && prev.approx_eq(next, 0.25)
        {
            return false;
        }
        self.rects.insert(key, next);
        true
    }

    #[inline]
    pub fn get(&self, id: &str) -> Option<AnchorRect> {
        self.rects.get(&WidgetId::new(id)).copied()
    }

    #[inline]
    pub fn remove(&mut self, id: &str) {
        self.rects.remove(&WidgetId::new(id));
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.rects.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
}

/// Window-wide single-owner keyboard focus manager (`FocusManager { focused_id }`).
///
/// Guarantees that at most ONE text field / focusable control across the entire window holds active
/// focus at any instant, cleanly transferring focus on click, `Tab` / `Shift+Tab`, or blurring on
/// empty canvas click.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusManager {
    pub focused_id: Option<WidgetId>,
}

impl FocusManager {
    #[inline]
    pub const fn new() -> Self {
        Self { focused_id: None }
    }

    /// Moves focus to `id`. Returns `true` if the focused widget changed.
    pub fn focus(&mut self, id: impl Into<WidgetId>) -> bool {
        let next = id.into();
        if self.focused_id.as_ref() == Some(&next) {
            return false;
        }
        self.focused_id = Some(next);
        true
    }

    /// Clears focus (`None`). Returns `true` if a widget was previously focused.
    pub fn blur(&mut self) -> bool {
        self.focused_id.take().is_some()
    }

    /// Clears focus only if `id` is currently focused.
    pub fn blur_if(&mut self, id: &str) -> bool {
        if self.is_focused(id) {
            self.focused_id = None;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn is_focused(&self, id: &str) -> bool {
        self.focused_id
            .as_ref()
            .is_some_and(|w| w.as_str() == id)
    }

    #[inline]
    pub fn focused(&self) -> Option<&WidgetId> {
        self.focused_id.as_ref()
    }

    /// Advances (`backwards == false`) or reverses (`backwards == true`) focus through `order`.
    pub fn focus_cycle(&mut self, order: &[&str], backwards: bool) -> Option<&WidgetId> {
        if order.is_empty() {
            return None;
        }
        let next_idx = match self
            .focused_id
            .as_ref()
            .and_then(|cur| order.iter().position(|&id| id == cur.as_str()))
        {
            Some(i) if backwards => {
                if i == 0 {
                    order.len() - 1
                } else {
                    i - 1
                }
            }
            Some(i) => (i + 1) % order.len(),
            None if backwards => order.len() - 1,
            None => 0,
        };
        self.focused_id = Some(WidgetId::new(order[next_idx]));
        self.focused_id.as_ref()
    }
}
