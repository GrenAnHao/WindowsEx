//! Shared reactive state, CLI-compatible enums, and animation polling for `macos-kit-studio`.

use macos_kit::chrome::{
    SidebarPresentationMode, SidebarRowDensity, ToolbarIslandIconOverlay,
};
use macos_kit::containers::{
    MacScrollState, SidebarSplitCollapseState, SortDirection, SplitViewPreset,
};
use macos_kit::controls::{CaretBlinkState, CheckState, SegmentedStyle};
use macos_kit::icons::MacIcon;
use macos_kit::motion::{AnalyticSpring1D, MacMotion};
use macos_kit::overlay_host::{
    AnchorRegistry, FocusManager, MenuInstanceState, NOTIFICATION_DEFAULT_LIFETIME_SECS,
    NotificationLane, OverlayInstanceId, SYSTEM_HUD_DEFAULT_LIFETIME_SECS, SaveDialogInstanceState,
    SaveDialogPopupKind, SystemHudSlot, WidgetId, notify_overlay_opened,
};
use macos_kit::overlays::{
    AlertLayout, DockPreviewState, MINI_HUD_SUBTITLE_HEIGHT_DIP, MINI_HUD_WIDTH_DIP,
    MenuBarHeightMode, MenuBarPolarity, MenuBarPolarityState, MenuConfirmFlashState,
    PopoverArrowAlignment, PopoverEdge, SaveDialogSize, SheetMotionState, TooltipWarmupPool,
};
use macos_kit::tokens::{NOTIFICATION_H_DIP, NOTIFICATION_W_DIP};
use macos_kit::{
    ControlSize, GlassBackdropMode, MacAccent, MacLanguage, MacTheme, OpticalComponentKind,
    OpticalTuningHandle, ScrollEdgeStyle,
};
use rune::{Color, Icon, Spring, TextEdit, Tx};
use shell_ui::optical_lab::{
    ComponentTuningSpec, DualSpringOscilloscope, FreeLensJelly2D, LabBackdropKind, LabParamId,
    LabRenderRequest, LabSpecimenKind, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
};
use shell_ui::MotionConfig;

/// Window width threshold (in DIPs) below which the right Inspector auto-collapses.
pub const INSPECTOR_AUTO_COLLAPSE_WIDTH_DIP: f32 = 1360.0;

/// Fixed height of Studio's floating frosted glass top toolbar (in DIPs), aligned 1:1 with the
/// `0..44 DIP` macOS 27 Full-Height Sidebar Traffic Lights safe zone.
pub const STUDIO_TOPBAR_HEIGHT_DIP: f32 = 44.0;

/// Fixed width of Studio's left navigation sidebar (in DIPs).
pub const STUDIO_SIDEBAR_WIDTH_DIP: f32 = 210.0;

/// Two-phase `tb-theme-toggle` Phase 1 (old icon shrink & fade-out in original polarity color): `80ms`.
pub const THEME_TOGGLE_PHASE1_SECS: f32 = 0.080;
/// Two-phase `tb-theme-toggle` Phase 2 (new icon critically damped expand & fade-in): `80ms`.
pub const THEME_TOGGLE_PHASE2_SECS: f32 = 0.080;
/// Total duration of the two-phase `tb-theme-toggle` icon swap (`160ms`).
pub const THEME_TOGGLE_TOTAL_SECS: f32 = THEME_TOGGLE_PHASE1_SECS + THEME_TOGGLE_PHASE2_SECS;
/// Minimum wrapper scale reached at the `80ms` midpoint swap (`1.0 -> 0.72 -> 1.0`).
const THEME_TOGGLE_MIN_SCALE: f32 = 0.72;

/// Normalized critically damped (`ζ = 1.00`, zero overshoot) unit ease mapping `u ∈ [0, 1] -> [0, 1]`.
#[inline]
fn critical_unit_ease(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    const K: f32 = 5.5;
    let norm = 1.0 - (1.0 + K) * (-K).exp();
    ((1.0 - (1.0 + K * u) * (-K * u).exp()) / norm).clamp(0.0, 1.0)
}

/// Sampled frame of [`ThemeToggleTransition`] for rendering `tb-theme-toggle`'s isolated icon layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeToggleIconSample {
    /// Whether the displayed glyph is the Dark-mode glyph (`true` = `SUN`, `false` = `MOON`).
    pub glyph_dark: bool,
    /// Polarity determining the glyph's ink color (`true` = Dark polarity, `false` = Light polarity).
    pub color_dark: bool,
    /// Glyph layer opacity in `[0.0, 1.0]`.
    pub opacity: f32,
    /// Glyph wrapper scale in `[0.72, 1.0]` (`1.0` at rest so Rune keeps `resting == true`).
    pub scale: f32,
}

/// Deterministic two-phase (`80ms + 80ms = 160ms`) Sun/Moon polarity swap state for `tb-theme-toggle`.
///
/// - **Phase 1 (`0..80ms`)**: renders OLD glyph (`from_dark ? SUN : MOON`) in its ORIGINAL polarity
///   color, fading & shrinking (`opacity: 1.0 -> 0.0`, `scale: 1.0 -> 0.72`).
/// - **Midpoint (`80ms`)**: atomically swaps glyph and polarity color with zero grey interpolation.
/// - **Phase 2 (`80..160ms`)**: renders NEW glyph (`to_dark ? SUN : MOON`) in target polarity color,
///   expanding & fading in with a critically damped (`ζ = 1.00`) curve (`opacity: 0.0 -> 1.0`,
///   `scale: 0.72 -> 1.0`), snapping to exact `(1.0, 1.0)` and marking finished at `160ms`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ThemeToggleTransition {
    pub active: bool,
    pub from_dark: bool,
    pub to_dark: bool,
    pub elapsed_secs: f32,
}

impl ThemeToggleTransition {
    #[inline]
    pub const fn idle() -> Self {
        Self {
            active: false,
            from_dark: true,
            to_dark: true,
            elapsed_secs: THEME_TOGGLE_TOTAL_SECS,
        }
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    #[inline]
    pub fn snap_idle(&mut self) {
        self.active = false;
        self.elapsed_secs = THEME_TOGGLE_TOTAL_SECS;
    }

    pub fn start(&mut self, from_dark: bool, to_dark: bool, reduce_motion: bool) {
        self.from_dark = from_dark;
        self.to_dark = to_dark;
        if reduce_motion || from_dark == to_dark {
            self.active = false;
            self.elapsed_secs = THEME_TOGGLE_TOTAL_SECS;
        } else {
            self.active = true;
            self.elapsed_secs = 0.0;
        }
    }

    /// Advances the transition by `dt` seconds. Returns `true` while transitioning or on the exact
    /// frame it snaps to finished (`elapsed >= 160ms`).
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if !self.active {
            return false;
        }
        if reduce_motion {
            self.snap_idle();
            return true;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        self.elapsed_secs = (self.elapsed_secs + dt).min(THEME_TOGGLE_TOTAL_SECS);
        if self.elapsed_secs >= THEME_TOGGLE_TOTAL_SECS - 1e-6 {
            self.snap_idle();
        }
        true
    }

    /// Samples the glyph identity, polarity color, opacity, and wrapper scale at the current time.
    pub fn sample(&self, current_dark: bool) -> ThemeToggleIconSample {
        if !self.active || self.elapsed_secs >= THEME_TOGGLE_TOTAL_SECS - 1e-6 {
            return ThemeToggleIconSample {
                glyph_dark: current_dark,
                color_dark: current_dark,
                opacity: 1.0,
                scale: 1.0,
            };
        }
        if self.elapsed_secs < THEME_TOGGLE_PHASE1_SECS {
            let u = (self.elapsed_secs / THEME_TOGGLE_PHASE1_SECS).clamp(0.0, 1.0);
            let e = critical_unit_ease(u);
            ThemeToggleIconSample {
                glyph_dark: self.from_dark,
                color_dark: self.from_dark,
                opacity: (1.0 - e).clamp(0.0, 1.0),
                scale: 1.0 - (1.0 - THEME_TOGGLE_MIN_SCALE) * e,
            }
        } else {
            let u = ((self.elapsed_secs - THEME_TOGGLE_PHASE1_SECS) / THEME_TOGGLE_PHASE2_SECS)
                .clamp(0.0, 1.0);
            let e = critical_unit_ease(u);
            ThemeToggleIconSample {
                glyph_dark: self.to_dark,
                color_dark: self.to_dark,
                opacity: e.clamp(0.0, 1.0),
                scale: THEME_TOGGLE_MIN_SCALE + (1.0 - THEME_TOGGLE_MIN_SCALE) * e,
            }
        }
    }
}

/// All 10 workbench pages registered in `MacSidebar`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum StudioPageId {
    #[default]
    Overview,
    Foundations,
    Buttons,
    Toggles,
    Sliders,
    Inputs,
    Progress,
    Containers,
    Overlays,
    MotionLab,
}

impl StudioPageId {
    /// Ordered list of all 10 Studio pages.
    pub const ALL: [StudioPageId; 10] = [
        Self::Overview,
        Self::Foundations,
        Self::Buttons,
        Self::Toggles,
        Self::Sliders,
        Self::Inputs,
        Self::Progress,
        Self::Containers,
        Self::Overlays,
        Self::MotionLab,
    ];

    /// Stable CLI/URL slug (`--page <slug>`).
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Foundations => "foundations",
            Self::Buttons => "buttons",
            Self::Toggles => "toggles",
            Self::Sliders => "sliders",
            Self::Inputs => "inputs",
            Self::Progress => "progress",
            Self::Containers => "containers",
            Self::Overlays => "overlays",
            Self::MotionLab => "motion-lab",
        }
    }

    /// Parses a page identifier from `--page <slug>`.
    pub fn from_slug(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "overview" | "home" => Some(Self::Overview),
            "foundations" | "tokens" | "colors" | "materials" => Some(Self::Foundations),
            "buttons" | "button" => Some(Self::Buttons),
            "toggles" | "toggle" | "switch" | "switches" => Some(Self::Toggles),
            "sliders" | "slider" | "dial" | "dials" => Some(Self::Sliders),
            "inputs" | "input" | "fields" | "steppers" => Some(Self::Inputs),
            "progress" | "badges" | "disclosure" => Some(Self::Progress),
            "containers" | "container" | "chrome" | "window" | "sidebar" | "table" => {
                Some(Self::Containers)
            }
            "overlays" | "overlay" | "menu" | "popover" | "alert" | "sheet" => {
                Some(Self::Overlays)
            }
            "motion-lab" | "motion" | "motionlab" | "optical-lab" | "optical" | "optics"
            | "lab" => Some(Self::MotionLab),
            _ => None,
        }
    }

    /// Localized page title.
    #[inline]
    pub const fn title(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::Overview, MacLanguage::En) => "1:1 Alignment Bench",
            (Self::Overview, MacLanguage::Zh) => "1:1 视觉对账台",
            (Self::Foundations, MacLanguage::En) => "Foundations",
            (Self::Foundations, MacLanguage::Zh) => "设计基座",
            (Self::Buttons, MacLanguage::En) => "Buttons",
            (Self::Buttons, MacLanguage::Zh) => "按钮",
            (Self::Toggles, MacLanguage::En) => "Toggles",
            (Self::Toggles, MacLanguage::Zh) => "开关与选择",
            (Self::Sliders, MacLanguage::En) => "Sliders & Dials",
            (Self::Sliders, MacLanguage::Zh) => "滑块与旋钮",
            (Self::Inputs, MacLanguage::En) => "Inputs & Steppers",
            (Self::Inputs, MacLanguage::Zh) => "输入与步进",
            (Self::Progress, MacLanguage::En) => "Progress & Badges",
            (Self::Progress, MacLanguage::Zh) => "进度与徽章",
            (Self::Containers, MacLanguage::En) => "Chrome & Containers",
            (Self::Containers, MacLanguage::Zh) => "窗口与容器",
            (Self::Overlays, MacLanguage::En) => "Overlays & Dialogs",
            (Self::Overlays, MacLanguage::Zh) => "浮层与弹窗",
            (Self::MotionLab, MacLanguage::En) => "Optical & Physics Lab",
            (Self::MotionLab, MacLanguage::Zh) => "光学与物理实验室",
        }
    }

    /// Localized concise page description.
    #[inline]
    pub const fn subtitle(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::Overview, MacLanguage::En) => {
                "Figma official 4x slice vs live Rune 2-pass wgpu rendering (Side-by-Side · Onion-Skin · Pixel Diff)"
            }
            (Self::Overview, MacLanguage::Zh) => {
                "Figma 原厂切片 vs Rune 实时渲染 1:1 叠图对账台（并排对比 · 50% 叠图 · ×5 像素误差热力图）"
            }
            (Self::Foundations, MacLanguage::En) => {
                "63 Colors (+ IC), 13 Accents, 22 Text Styles, 8 GlassTiers, 10 Materials, 48 Icons & 21 Pointers"
            }
            (Self::Foundations, MacLanguage::Zh) => {
                "63 色彩（含高对比 IC）、13 强调色、22 排版、8 档玻璃与 10 档材质、48 图标与 21 光标"
            }
            (Self::Buttons, MacLanguage::En) => {
                "7 SwiftUI ButtonRoles, MacToggleButton, MacIconButton & MacArrowButton"
            }
            (Self::Buttons, MacLanguage::Zh) => {
                "7 种 SwiftUI 角色按钮、切换按钮、图标按钮与方向按钮（Large/XL 全胶囊）"
            }
            (Self::Toggles, MacLanguage::En) => {
                "MacSwitch (Off/On + MagnifyLens), tri-state MacCheckbox & MacRadio (incl. Mixed)"
            }
            (Self::Toggles, MacLanguage::Zh) => {
                "液态透镜开关（严格 Off/On）、三态复选框与三态单选框组"
            }
            (Self::Sliders, MacLanguage::En) => {
                "Continuous, Ticked, CenterBiased & CenterBiasedTicked Sliders, MagnifyLens & 16..36pt MacDial"
            }
            (Self::Sliders, MacLanguage::Zh) => {
                "连续 / 刻度 / 双向 / 双向刻度滑块（按下透镜放大）与 16..36pt 圆形旋钮"
            }
            (Self::Inputs, MacLanguage::En) => {
                "Segmented, 3 SearchFields (incl. Glass ToolbarPill), Fields, PopUp/PullDown, 3 Steppers, ColorWell/ColorWheel & ImageWell"
            }
            (Self::Inputs, MacLanguage::Zh) => {
                "分段、3 种搜索框（含玻璃 ToolbarPill）、输入框、弹出按钮、3 步进器与色彩轮/图像井"
            }
            (Self::Progress, MacLanguage::En) => {
                "ProgressBar, ProgressRing, 8-blade Spinner, rounded-rect Disclosure, Badges & Keycaps"
            }
            (Self::Progress, MacLanguage::Zh) => {
                "线性与环形进度、8 叶加载指示器、圆角展开控件、徽章标签与快捷键帽"
            }
            (Self::Containers, MacLanguage::En) => {
                "4 WindowChrome configs, 5-tab Utility Panel, MacSplitView, Sidebar, GroupedForm, Table/Outline & ScrollArea"
            }
            (Self::Containers, MacLanguage::Zh) => {
                "4 种窗口顶栏、5 标签工具面板、分栏 SplitView、侧边栏、分组表单、表格大纲与原生滚动条"
            }
            (Self::Overlays, MacLanguage::En) => {
                "Live stage triggers for Menu, Popover, Alert, SaveDialog, Sheet, Tooltip, Banner & HUD"
            }
            (Self::Overlays, MacLanguage::Zh) => {
                "一键现场弹出菜单（确认闪烁/Alt 交替）、气泡、警告框、存储面板、工作表与通知"
            }
            (Self::MotionLab, MacLanguage::En) => {
                "2-Pass wgpu Snell refraction, 4x nearest texel loupe, 17-ray cross-section & 120Hz dual-spring oscilloscope"
            }
            (Self::MotionLab, MacLanguage::Zh) => {
                "双 Pass wgpu Snell 折射光学、4x 最近邻纹素放大镜、17 光束实时光追与 120Hz 双弹簧示波器"
            }
        }
    }

    /// Sidebar section index (`0 = Discover`, `1 = Controls`, `2 = Layout & Overlays`, `3 = Physics`).
    #[inline]
    pub const fn section_index(self) -> usize {
        match self {
            Self::Overview | Self::Foundations => 0,
            Self::Buttons | Self::Toggles | Self::Sliders | Self::Inputs | Self::Progress => 1,
            Self::Containers | Self::Overlays => 2,
            Self::MotionLab => 3,
        }
    }

    /// Sidebar section heading for `section_index`.
    #[inline]
    pub const fn section_title(section_index: usize, lang: MacLanguage) -> &'static str {
        match (section_index, lang) {
            (0, MacLanguage::En) => "1:1 Alignment Bench",
            (0, MacLanguage::Zh) => "1:1 视觉对账台",
            (1, MacLanguage::En) => "Core Controls",
            (1, MacLanguage::Zh) => "核心交互控件",
            (2, MacLanguage::En) => "Chrome & Overlays",
            (2, MacLanguage::Zh) => "容器与浮层",
            (_, MacLanguage::En) => "Physics & Shell",
            (_, MacLanguage::Zh) => "动效与桌面预览",
        }
    }

    /// SF-style pure vector icon for sidebar rows (zero placeholder triangles or mismatched search icons).
    #[inline]
    pub const fn icon(self) -> &'static Icon {
        match self {
            Self::Overview => &MacIcon::SPARKLES,
            Self::Foundations => &MacIcon::SLIDERS_HORIZONTAL,
            Self::Buttons => &MacIcon::BUTTON_CAPSULE,
            Self::Toggles => &MacIcon::CHECKMARK_CIRCLE,
            Self::Sliders => &MacIcon::SPEAKER_WAVE,
            Self::Inputs => &MacIcon::TEXT_CURSOR_FIELD,
            Self::Progress => &MacIcon::REFRESH,
            Self::Containers => &MacIcon::SIDEBAR_LEFT,
            Self::Overlays => &MacIcon::BELL,
            Self::MotionLab => &MacIcon::OPTICAL_LENS,
        }
    }

    /// Searchable keyword corpus covering EN/ZH component and concept names.
    #[inline]
    pub const fn keywords(self) -> &'static str {
        match self {
            Self::Overview => "overview bento summary dashboard 总览 仪表盘",
            Self::Foundations => {
                "foundations colors ic high contrast gray accent typography text styles glass tier smalltinted smallinactive materials icons pointers 色彩 强调色 灰色 字体 玻璃 材质 图标 光标"
            }
            Self::Buttons => {
                "buttons buttonrole prominent destructive tinted borderless glass togglebutton iconbutton arrowbutton 按钮"
            }
            Self::Toggles => {
                "toggles switch magnifylens checkbox mixed radio radiogroup 开关 复选框 单选 液态透镜"
            }
            Self::Sliders => {
                "sliders ticked center biased centerbiased centerbiasedticked dial rotary magnifylens 滑块 刻度 旋钮"
            }
            Self::Inputs => {
                "inputs segmented textfield securefield searchfield toolbarpill contentareapill combobox popup pulldown stepper colorwell colorwheel imagewell 分段 输入框 搜索 步进 颜色井 色彩轮"
            }
            Self::Progress => {
                "progress bar ring spinner disclosure badge tag keycap divider 进度 菊花 展开 徽章 标签 键帽"
            }
            Self::Containers => {
                "containers window chrome traffic lights utility panel tabbar toolbar splitview sidebar groupedform groupbox table list outlineview scrollarea scrollbar 窗口 分栏 侧边栏 表单 表格 滚动条"
            }
            Self::Overlays => {
                "overlays menu confirm flash alt option popover alert savedialog sheet tooltip notification banner minihud 菜单 气泡 警告 存储 通知"
            }
            Self::MotionLab => {
                "motion lab optical optics snell refraction loupe oscilloscope time_scale timescale spring zeta pressenergize magnifylens menubar notch dock fisheye 光学 物理 折射 放大镜 示波器 动效 实验室 慢放 弹簧 菜单栏 程序坞 鱼眼"
            }
        }
    }

    /// Returns `true` when this page matches the sidebar search `query`.
    pub fn matches_query(self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        self.slug().contains(&q)
            || self.title(MacLanguage::En).to_ascii_lowercase().contains(&q)
            || self.title(MacLanguage::Zh).to_ascii_lowercase().contains(&q)
            || self.keywords().to_ascii_lowercase().contains(&q)
    }

    /// Filters all 10 pages in canonical order matching `query`.
    pub fn filter_pages(query: &str) -> Vec<StudioPageId> {
        Self::ALL
            .iter()
            .copied()
            .filter(|page| page.matches_query(query))
            .collect()
    }
}

/// Four switchable procedural stage backdrops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum StudioBackdrop {
    #[default]
    VividTahoeWallpaper,
    PureWhite,
    DarkMatte,
    SplitLightDark,
}

impl StudioBackdrop {
    pub const ALL: [StudioBackdrop; 4] = [
        Self::VividTahoeWallpaper,
        Self::PureWhite,
        Self::DarkMatte,
        Self::SplitLightDark,
    ];

    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::VividTahoeWallpaper => "vivid",
            Self::PureWhite => "white",
            Self::DarkMatte => "dark",
            Self::SplitLightDark => "split",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
        match s.as_str() {
            "vivid" | "wallpaper" | "tahoe" | "vividtahoe" => Some(Self::VividTahoeWallpaper),
            "white" | "purewhite" | "light" => Some(Self::PureWhite),
            "dark" | "darkmatte" | "matte" => Some(Self::DarkMatte),
            "split" | "splitlightdark" => Some(Self::SplitLightDark),
            _ => None,
        }
    }

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::VividTahoeWallpaper => 0,
            Self::PureWhite => 1,
            Self::DarkMatte => 2,
            Self::SplitLightDark => 3,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::VividTahoeWallpaper,
            1 => Self::PureWhite,
            2 => Self::DarkMatte,
            _ => Self::SplitLightDark,
        }
    }

    #[inline]
    pub const fn short_label(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::VividTahoeWallpaper, MacLanguage::En) => "Tahoe",
            (Self::VividTahoeWallpaper, MacLanguage::Zh) => "壁纸",
            (Self::PureWhite, MacLanguage::En) => "White",
            (Self::PureWhite, MacLanguage::Zh) => "纯白",
            (Self::DarkMatte, MacLanguage::En) => "Dark",
            (Self::DarkMatte, MacLanguage::Zh) => "暗色",
            (Self::SplitLightDark, MacLanguage::En) => "Split",
            (Self::SplitLightDark, MacLanguage::Zh) => "分屏",
        }
    }

    #[inline]
    pub const fn label(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::VividTahoeWallpaper, MacLanguage::En) => "Vivid Tahoe Wallpaper",
            (Self::VividTahoeWallpaper, MacLanguage::Zh) => "Tahoe 渐变壁纸",
            (Self::PureWhite, MacLanguage::En) => "Pure White (#F8F7F4)",
            (Self::PureWhite, MacLanguage::Zh) => "纯白 (#F8F7F4)",
            (Self::DarkMatte, MacLanguage::En) => "Dark Matte (#14161D)",
            (Self::DarkMatte, MacLanguage::Zh) => "深色哑光",
            (Self::SplitLightDark, MacLanguage::En) => "Upper-Light / Lower-Dark Split",
            (Self::SplitLightDark, MacLanguage::Zh) => "上白下深分屏",
        }
    }
}

/// Top-level visual verification mode for the 1:1 Figma vs Rune Alignment Bench.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum CompareMode {
    /// Left: official `figma-native` PNG slice; Right: live Rune render at exact same size & bg.
    #[default]
    SideBySide,
    /// Semi-transparent Figma PNG (`50%` default) overlaid directly on live Rune controls.
    OnionSkin,
    /// `|Figma_RGB - Rune_RGB| * 5.0` offscreen pixel difference heatmap + MAE stats.
    PixelDiff,
}

impl CompareMode {
    pub const ALL: [CompareMode; 3] = [Self::SideBySide, Self::OnionSkin, Self::PixelDiff];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::SideBySide => 0,
            Self::OnionSkin => 1,
            Self::PixelDiff => 2,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::SideBySide,
            1 => Self::OnionSkin,
            _ => Self::PixelDiff,
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
        match s.as_str() {
            "sidebyside" | "sbs" | "side" => Some(Self::SideBySide),
            "onionskin" | "onion" | "overlay" => Some(Self::OnionSkin),
            "pixeldiff" | "diff" | "heatmap" => Some(Self::PixelDiff),
            _ => None,
        }
    }

    #[inline]
    pub const fn label(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::SideBySide, MacLanguage::En) => "Side-by-Side",
            (Self::SideBySide, MacLanguage::Zh) => "并排对比",
            (Self::OnionSkin, MacLanguage::En) => "Onion-Skin 50%",
            (Self::OnionSkin, MacLanguage::Zh) => "50% 叠图",
            (Self::PixelDiff, MacLanguage::En) => "Pixel Diff ×5",
            (Self::PixelDiff, MacLanguage::Zh) => "误差热力图",
        }
    }

    /// Compact label tailored for the narrow `286pt` right Inspector segmented control.
    #[inline]
    pub const fn compact_label(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::SideBySide, MacLanguage::En) => "Side",
            (Self::SideBySide, MacLanguage::Zh) => "并排",
            (Self::OnionSkin, MacLanguage::En) => "Onion",
            (Self::OnionSkin, MacLanguage::Zh) => "叠图",
            (Self::PixelDiff, MacLanguage::En) => "Diff ×5",
            (Self::PixelDiff, MacLanguage::Zh) => "误差",
        }
    }
}

/// Active live overlay trigger showcased on the `overlays` page / top window layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum OverlayKind {
    #[default]
    None,
    Menu,
    Popover,
    Alert,
    SaveDialog,
    Sheet,
    Tooltip,
    Notification,
    MiniHud,
}

/// Self-contained payload for a live top-right notification inside
/// [`StudioState::notification_lane`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudioNotificationPayload {
    pub title_en: &'static str,
    pub title_zh: &'static str,
    pub body_en: &'static str,
    pub body_zh: &'static str,
    pub timestamp_en: &'static str,
    pub timestamp_zh: &'static str,
    pub stacked: bool,
    pub thumbnail: bool,
}

/// Self-contained payload for a live bottom-center system HUD inside
/// [`StudioState::system_hud_slot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudioHudPayload {
    pub brightness: bool,
    pub level: u8,
    pub muted: bool,
}

/// Time scale presets exposed in the top toolbar and Motion Lab.
pub const TIME_SCALE_PRESETS: [f32; 4] = [0.25, 0.5, 1.0, 0.0];

/// Complete mutable state of `macos-kit-studio`.
pub struct StudioState {
    // Global workbench controls
    pub active_page: StudioPageId,
    pub compare_mode: CompareMode,
    pub onion_opacity: f32,
    pub active_bench_idx: usize,
    pub bench_segmented_style: SegmentedStyle,
    pub bench_sliders_full: bool,
    pub bench_live_switch: bool,
    pub bench_live_slider: f32,
    pub bench_live_slider_ticked: f32,
    pub bench_live_seg: usize,
    pub search_edit: TextEdit,
    pub backdrop: StudioBackdrop,
    pub theme: MacTheme,
    /// Two-phase `80ms + 80ms` (`160ms`) Sun/Moon polarity transition for `"tb-theme-toggle"`.
    pub theme_toggle_transition: ThemeToggleTransition,
    pub window_active: bool,
    pub window_width: f32,
    pub window_height: f32,
    pub inspector_open: bool,
    pub inspector_user_override: Option<bool>,
    pub time_scale: f32,
    pub option_alt_held: bool,
    pub stage_scroll: MacScrollState,
    /// Real-time window-coordinate anchor registry for trigger buttons & popovers.
    pub anchors: AnchorRegistry,
    /// Global single-owner focus coordinator across inputs, sidebar search, dialogs & lists.
    pub focus: FocusManager,
    /// Shared macOS 27 breathing insertion caret clock (`0.5s` solid hold -> `1.0s` cosine breath).
    pub caret_blink: CaretBlinkState,
    /// Tracks whether the focused text caret was still inside the `0.5s` solid typing window on
    /// the last poll so we commit exactly once when transitioning into smooth `Cycle` breathing.
    caret_was_solid: bool,
    /// Remaining route-switch cut ticks (`2 -> 1 -> 0`) keeping `studio-stage` under
    /// `El::instant_changes()` during the exact route-switch commit (0 ms hard cut) while letting
    /// the left sidebar active selection pill and subsequent in-page springs animate smoothly.
    pub route_cut_frames: u8,
    /// Monotonic optical backdrop cache invalidation epoch bumped on every route switch.
    pub backdrop_invalidation_epoch: u64,

    // Overview & Foundations
    pub overview_switch: bool,
    pub overview_slider: f32,
    pub overview_seg: usize,
    pub foundations_ic_diff: bool,
    pub selected_icon_idx: usize,
    pub selected_pointer_idx: usize,

    // Buttons page
    pub button_clicks: u32,
    pub last_button_role: String,
    pub toggle_btn_on: bool,
    pub arrow_step: i32,

    // Toggles page
    pub switch_wifi: bool,
    pub switch_bluetooth: bool,
    pub switch_lens_preview: bool,
    pub checkbox_state: CheckState,
    pub checkbox_secondary: CheckState,
    pub radio_selected: usize,

    // Sliders & Dials page
    pub slider_continuous: f32,
    pub slider_continuous_dragging: bool,
    pub slider_ticked: f32,
    pub slider_ticked_dragging: bool,
    pub slider_center: f32,
    pub slider_center_dragging: bool,
    pub slider_center_ticked: f32,
    pub slider_center_ticked_dragging: bool,
    pub dial_angle: f32,

    // Inputs & Steppers page
    pub seg_selected: usize,
    pub seg_action_last: String,
    pub demo_rest_edit: TextEdit,
    pub demo_hover_edit: TextEdit,
    pub demo_solid_edit: TextEdit,
    pub demo_breath_edit: TextEdit,
    pub text_edit: TextEdit,
    pub text_invalid: bool,
    pub secure_edit: TextEdit,
    pub secure_revealed: bool,
    pub search_content_edit: TextEdit,
    pub search_demo_edit: TextEdit,
    pub search_dialog_edit: TextEdit,
    pub combo_edit: TextEdit,
    pub combo_open: bool,
    pub popup_selected: usize,
    pub popup_open: bool,
    pub popup_chevron_selected: usize,
    pub popup_chevron_open: bool,
    pub pulldown_open: bool,
    pub pulldown_last: String,
    pub stepper_no_field: f64,
    pub stepper_inside: f64,
    pub stepper_outside: f64,
    pub well_color: Color,
    pub well_open: bool,
    pub well_wheel_active: bool,
    pub image_well_targeted: bool,

    // Progress & Badges page
    pub progress_value: f32,
    pub progress_auto: bool,
    pub disclosure_open: bool,
    pub disclosure_glass_open: bool,
    pub tag_selected: usize,
    pub removable_tags: Vec<String>,

    // Containers & Chrome page
    pub container_chrome_tab: usize,
    pub container_sidebar_mode: SidebarPresentationMode,
    pub container_sidebar_density: SidebarRowDensity,
    pub container_sidebar_edge: ScrollEdgeStyle,
    pub container_sidebar_collapsed: bool,
    pub container_sidebar_folder_open: bool,
    pub container_sidebar_selected: usize,
    pub container_util_tab: usize,
    pub container_form_wifi: bool,
    pub container_form_notifications: bool,
    pub container_table_sort_col: String,
    pub container_table_sort_dir: SortDirection,
    pub container_table_selected: usize,
    pub container_list_selected: usize,
    pub container_outline_src_open: bool,
    pub container_outline_crates_open: bool,
    pub container_outline_selected: String,
    pub container_scroll_edge: ScrollEdgeStyle,
    pub container_scroll_state: MacScrollState,
    pub container_split_state: SidebarSplitCollapseState,

    // Overlays page (strictly per-WidgetId isolated states)
    pub active_overlay: OverlayKind,
    pub overlay_menu_checked: bool,
    pub overlay_menu_last_action: String,
    pub overlay_menu_flash: Option<MenuConfirmFlashState>,
    pub overlay_menu_alt_override: bool,
    pub popup_menu: MenuInstanceState,
    pub inline_menu: MenuInstanceState,
    pub modal_save_dialog: SaveDialogInstanceState,
    pub inline_save_dialog: SaveDialogInstanceState,
    pub overlay_popover_edge: PopoverEdge,
    pub overlay_popover_align: PopoverArrowAlignment,
    pub overlay_popover_true_tone: bool,
    pub overlay_popover_auto_bright: bool,
    pub overlay_alert_layout: AlertLayout,
    pub overlay_alert_scrim: bool,
    pub overlay_save_size: SaveDialogSize,
    pub overlay_sheet_motion: SheetMotionState,
    pub overlay_sheet_include_variants: bool,
    pub tooltip_pool: TooltipWarmupPool,
    pub tooltip_hovered: bool,
    pub tooltip_demo_open: bool,
    pub overlay_notif_stacked: bool,
    pub overlay_notif_thumbnail: bool,
    pub overlay_hud_level: u8,
    pub overlay_hud_muted: bool,
    pub overlay_hud_brightness: bool,
    /// Channel A: physically isolated top-right notification stack inside `TopmostFloatingLayer`.
    pub notification_lane: NotificationLane<StudioNotificationPayload>,
    /// Channel B: physically isolated bottom-center system HUD slot inside `TopmostFloatingLayer`.
    pub system_hud_slot: SystemHudSlot<StudioHudPayload>,

    // Motion Lab / Optical & Physics Lab page
    pub motion_spring_duration: f32,
    pub motion_spring_zeta: f32,
    pub motion_bento_active: usize,
    pub motion_target_flipped: bool,
    pub motion_spring_probe: AnalyticSpring1D,
    pub motion_switch_on: bool,
    pub motion_switch_lens: bool,
    pub motion_slider_val: f32,
    pub motion_slider_dragging: bool,
    pub motion_popover_open: bool,
    pub motion_popover_edge: PopoverEdge,
    pub motion_menubar_height: MenuBarHeightMode,
    pub motion_menubar_polarity: MenuBarPolarityState,
    pub motion_dock: DockPreviewState,

    // Optical & Physics Lab (2-Pass wgpu Snell refraction + 4x Nearest Loupe + 120Hz Oscilloscope)
    pub optical_bank: OpticalTuningHandle,
    pub lab_specs_by_kind: [ComponentTuningSpec; OpticalComponentKind::COUNT],
    pub lab_specimen: LabSpecimenKind,
    pub lab_backdrop: LabBackdropKind,
    pub lab_backdrop_menu_open: bool,
    pub lab_debug_view: ShaderDebugView,
    pub lab_spec: ComponentTuningSpec,
    pub lab_osc: DualSpringOscilloscope,
    pub lab_jelly: FreeLensJelly2D,
    pub lab_popover_side: PopoverArrowSide,
    pub lab_popover_align: PopoverArrowAlign,
    pub lab_free_lens_offset: [f32; 2],
    pub lab_loupe_focus: Option<[f32; 2]>,
    pub lab_dragging: bool,
    pub lab_drag_start_pos: f32,
    pub lab_drag_start_offset: [f32; 2],
    pub lab_rack_scroll: MacScrollState,
    pub lab_drawer_open: [bool; 3],
    pub lab_last_param_click: Option<(LabParamId, f64)>,
    pub lab_toast: Option<(String, f64)>,

    // Real Interactive Specimen States (1x Live Stage)
    pub lab_switch_on: bool,
    pub lab_slider_val: f32,
    pub lab_slider_dragging: bool,
    pub lab_center_slider_val: f32,
    pub lab_center_slider_dragging: bool,
    pub lab_segmented_idx: usize,
    pub lab_search_edit: TextEdit,
    pub lab_search_submitted: Option<String>,
    pub lab_input_edit: TextEdit,
    pub lab_input_submitted: Option<String>,
    pub lab_button_clicks: u32,
    pub lab_popover_true_tone: bool,
    pub lab_popover_exposure: f32,
    pub lab_player_playing: bool,
    pub lab_player_track_idx: usize,
    pub lab_player_progress: f32,
    pub lab_click_pulse_rem_s: f32,
    pub lab_free_lens_last_drag: Option<(f64, f32, f32)>,
    pub lab_free_lens_drag_vel: [f32; 2],

    // Monotonic poll clocks
    pub last_poll_secs: Option<f64>,
    pub scaled_clock_secs: f64,
    pub wall_clock_secs: f64,
}

impl Default for StudioState {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioState {
    /// Constructs a rich initial workbench state ready for immediate interaction or `--snap`.
    #[allow(clippy::too_many_lines)]
    pub fn new() -> Self {
        let optical_bank = OpticalTuningHandle::new();
        let theme = MacTheme::dark()
            .with_dpi_scale(1.5)
            .with_backdrop_mode(GlassBackdropMode::InWindowBlur)
            .with_optical_profile(optical_bank.id());
        let lab_specs_by_kind = OpticalComponentKind::ALL
            .map(|k| ComponentTuningSpec::official_preset(k, ControlSize::Medium));
        let mut sheet_motion = SheetMotionState::new(true, 12.0);
        sheet_motion.set_open(true, true);
        let mut demo_solid_edit = TextEdit::new("Tahoe 2026 液态");
        demo_solid_edit.set_caret(demo_solid_edit.text.len());
        let mut demo_breath_edit = TextEdit::new("Liquid Glass");
        demo_breath_edit.set_caret(demo_breath_edit.text.len());

        Self {
            active_page: StudioPageId::Overview,
            compare_mode: CompareMode::SideBySide,
            onion_opacity: 0.50,
            active_bench_idx: 0,
            bench_segmented_style: SegmentedStyle::Accent,
            bench_sliders_full: false,
            bench_live_switch: true,
            bench_live_slider: 0.68,
            bench_live_slider_ticked: 0.72,
            bench_live_seg: 1,
            search_edit: TextEdit::new(""),
            backdrop: StudioBackdrop::VividTahoeWallpaper,
            theme,
            theme_toggle_transition: ThemeToggleTransition::idle(),
            window_active: true,
            window_width: 1440.0,
            window_height: 900.0,
            inspector_open: false,
            inspector_user_override: None,
            time_scale: 1.0,
            option_alt_held: false,
            stage_scroll: MacScrollState::new(),
            anchors: AnchorRegistry::new(),
            focus: FocusManager::new(),
            caret_blink: CaretBlinkState::new(),
            caret_was_solid: true,
            route_cut_frames: 0,
            backdrop_invalidation_epoch: 0,

            overview_switch: true,
            overview_slider: 0.68,
            overview_seg: 1,
            foundations_ic_diff: true,
            selected_icon_idx: 0,
            selected_pointer_idx: 0,

            button_clicks: 0,
            last_button_role: "None".to_owned(),
            toggle_btn_on: true,
            arrow_step: 1,

            switch_wifi: true,
            switch_bluetooth: false,
            switch_lens_preview: true,
            checkbox_state: CheckState::Checked,
            checkbox_secondary: CheckState::Mixed,
            radio_selected: 0,

            slider_continuous: 0.62,
            slider_continuous_dragging: false,
            slider_ticked: 3.0,
            slider_ticked_dragging: false,
            slider_center: 0.35,
            slider_center_dragging: false,
            slider_center_ticked: -0.33,
            slider_center_ticked_dragging: false,
            dial_angle: 135.0,

            seg_selected: 1,
            seg_action_last: "Ready".to_owned(),
            demo_rest_edit: TextEdit::new("Project Notes"),
            demo_hover_edit: TextEdit::new("Design Tokens"),
            demo_solid_edit,
            demo_breath_edit,
            text_edit: TextEdit::new("Liquid Glass Studio"),
            text_invalid: false,
            secure_edit: TextEdit::new("tahoe-27.0.2"),
            secure_revealed: false,
            search_content_edit: TextEdit::new("Liquid Glass"),
            search_demo_edit: TextEdit::new("ControlSize"),
            search_dialog_edit: TextEdit::new("Sidebar"),
            combo_edit: TextEdit::new("MacWindowChrome"),
            combo_open: false,
            popup_selected: 2,
            popup_open: false,
            popup_chevron_selected: 1,
            popup_chevron_open: false,
            pulldown_open: false,
            pulldown_last: "Duplicate".to_owned(),
            stepper_no_field: 8.0,
            stepper_inside: 24.0,
            stepper_outside: 16.0,
            well_color: MacAccent::Blue.color(true, false),
            well_open: false,
            well_wheel_active: false,
            image_well_targeted: false,

            progress_value: 0.64,
            progress_auto: false,
            disclosure_open: true,
            disclosure_glass_open: false,
            tag_selected: 0,
            removable_tags: vec![
                "SwiftUI".to_owned(),
                "Liquid Glass".to_owned(),
                "Tahoe 27.0.2".to_owned(),
                "Zero Win32".to_owned(),
            ],

            container_chrome_tab: 1,
            container_sidebar_mode: SidebarPresentationMode::EdgeToEdge,
            container_sidebar_density: SidebarRowDensity::Medium,
            container_sidebar_edge: ScrollEdgeStyle::Soft,
            container_sidebar_collapsed: false,
            container_sidebar_folder_open: true,
            container_sidebar_selected: 0,
            container_util_tab: 0,
            container_form_wifi: true,
            container_form_notifications: true,
            container_table_sort_col: "name".to_owned(),
            container_table_sort_dir: SortDirection::Ascending,
            container_table_selected: 0,
            container_list_selected: 0,
            container_outline_src_open: true,
            container_outline_crates_open: true,
            container_outline_selected: "macos-kit".to_owned(),
            container_scroll_edge: ScrollEdgeStyle::Soft,
            container_scroll_state: MacScrollState::new(),
            container_split_state: SplitViewPreset::Window.collapse_state(),

            active_overlay: OverlayKind::None,
            overlay_menu_checked: true,
            overlay_menu_last_action: "None".to_owned(),
            overlay_menu_flash: None,
            overlay_menu_alt_override: false,
            popup_menu: MenuInstanceState::new(WidgetId::new("ov-popup-menu"), false)
                .with_checked("liquid-refraction"),
            inline_menu: MenuInstanceState::new(WidgetId::new("ov-inline-menu"), true)
                .with_checked("liquid-refraction"),
            modal_save_dialog: SaveDialogInstanceState::new(
                WidgetId::new("modal-save-dialog"),
                "Tahoe-27.tokens.json",
                "Liquid Glass",
            ),
            inline_save_dialog: SaveDialogInstanceState::new(
                WidgetId::new("inline-save-dialog"),
                "Tahoe-27.tokens.json",
                "Liquid Glass",
            ),
            overlay_popover_edge: PopoverEdge::Top,
            overlay_popover_align: PopoverArrowAlignment::Center,
            overlay_popover_true_tone: true,
            overlay_popover_auto_bright: true,
            overlay_alert_layout: AlertLayout::SideBySide,
            overlay_alert_scrim: false,
            overlay_save_size: SaveDialogSize::Small,
            overlay_sheet_motion: sheet_motion,
            overlay_sheet_include_variants: true,
            tooltip_pool: TooltipWarmupPool::new(),
            tooltip_hovered: false,
            tooltip_demo_open: false,
            overlay_notif_stacked: false,
            overlay_notif_thumbnail: true,
            overlay_hud_level: 72,
            overlay_hud_muted: false,
            overlay_hud_brightness: false,
            notification_lane: NotificationLane::new(),
            system_hud_slot: SystemHudSlot::new(),

            motion_spring_duration: 0.24,
            motion_spring_zeta: 0.78,
            motion_bento_active: 0,
            motion_target_flipped: false,
            motion_spring_probe: AnalyticSpring1D::normalized(0.0),
            motion_switch_on: true,
            motion_switch_lens: true,
            motion_slider_val: 0.58,
            motion_slider_dragging: true,
            motion_popover_open: true,
            motion_popover_edge: PopoverEdge::Top,
            motion_menubar_height: MenuBarHeightMode::Notch45,
            motion_menubar_polarity: MenuBarPolarityState::new(MenuBarPolarity::OverDark),
            motion_dock: DockPreviewState::default(),

            optical_bank,
            lab_specs_by_kind,
            lab_specimen: LabSpecimenKind::Switch,
            lab_backdrop: LabBackdropKind::DiagonalStripesRuler,
            lab_backdrop_menu_open: false,
            lab_debug_view: ShaderDebugView::FinalComposite,
            lab_spec: ComponentTuningSpec::official_preset(
                LabSpecimenKind::Switch,
                ControlSize::Medium,
            ),
            lab_osc: DualSpringOscilloscope::new(1.0, 0.0),
            lab_jelly: FreeLensJelly2D::new(),
            lab_popover_side: PopoverArrowSide::Top,
            lab_popover_align: PopoverArrowAlign::Start,
            lab_free_lens_offset: [0.0, 0.0],
            lab_loupe_focus: None,
            lab_dragging: false,
            lab_drag_start_pos: 1.0,
            lab_drag_start_offset: [0.0, 0.0],
            lab_rack_scroll: MacScrollState::new(),
            lab_drawer_open: [true, true, true],
            lab_last_param_click: None,
            lab_toast: None,

            lab_switch_on: true,
            lab_slider_val: 0.68,
            lab_slider_dragging: false,
            lab_center_slider_val: 0.36,
            lab_center_slider_dragging: false,
            lab_segmented_idx: 1,
            lab_search_edit: TextEdit::new(""),
            lab_search_submitted: None,
            lab_input_edit: TextEdit::new("Liquid Glass 27"),
            lab_input_submitted: None,
            lab_button_clicks: 0,
            lab_popover_true_tone: true,
            lab_popover_exposure: 0.65,
            lab_player_playing: false,
            lab_player_track_idx: 0,
            lab_player_progress: 0.34,
            lab_click_pulse_rem_s: 0.0,
            lab_free_lens_last_drag: None,
            lab_free_lens_drag_vel: [0.0, 0.0],

            last_poll_secs: None,
            scaled_clock_secs: 0.0,
            wall_clock_secs: 0.0,
        }
    }

    /// Returns the effective `El::time_scale` multiplier honoring `theme.reduce_motion`.
    #[inline]
    pub fn effective_time_scale(&self) -> f32 {
        MacMotion::effective_time_scale(self.time_scale, self.theme.reduce_motion)
    }

    /// Index inside [`TIME_SCALE_PRESETS`] matching `self.time_scale` (`0.25/0.5/1.0/0.0`).
    pub fn time_scale_preset_index(&self) -> Option<usize> {
        TIME_SCALE_PRESETS
            .iter()
            .position(|&p| (p - self.time_scale).abs() < 0.01)
    }

    /// Sets a time-scale preset index (`0..4`).
    pub fn select_time_scale_preset(&mut self, index: usize) {
        if index < TIME_SCALE_PRESETS.len() {
            self.time_scale = TIME_SCALE_PRESETS[index];
        }
    }

    /// Custom Motion Lab [`Spring`] built from `motion_spring_duration` (`T`) and `motion_spring_zeta` (`ζ`).
    #[inline]
    pub fn custom_spring(&self) -> Spring {
        let t = self.motion_spring_duration.clamp(0.06, 0.85);
        let zeta = self.motion_spring_zeta.clamp(0.35, 1.25);
        let bounce = 1.0 - zeta;
        MacMotion::resolve(Spring::new(t, bounce), self.theme.reduce_motion)
    }

    /// Immediately dismisses every transient overlay, dropdown menu, popover, tooltip, and color
    /// well before rendering a new page (Module 4 route-switch hygiene).
    pub fn dismiss_all_page_overlays(&mut self) {
        if self.active_overlay == OverlayKind::Sheet {
            self.overlay_sheet_motion.set_open(false, true);
        }
        self.active_overlay = OverlayKind::None;
        self.overlay_menu_flash = None;
        self.popup_menu.reset_transient();
        self.inline_menu.reset_transient();
        self.modal_save_dialog.close_popup();
        self.inline_save_dialog.close_popup();
        self.tooltip_demo_open = false;
        self.tooltip_hovered = false;
        let now_ms = self.clock_ms();
        self.tooltip_pool.leave_target(now_ms);
        self.combo_open = false;
        self.popup_open = false;
        self.popup_chevron_open = false;
        self.pulldown_open = false;
        self.well_open = false;
        self.lab_backdrop_menu_open = false;
        self.notification_lane.clear_immediate();
        self.system_hud_slot.clear_immediate();
    }

    /// Switches active workbench page atomically (`0 ms` stage hard cut), dismisses all transient
    /// overlays, clears focus, and invalidates GPU/CPU optical backdrop caches so stale page pixels
    /// can never ghost inside glass surfaces on the next frame.
    pub fn select_page(&mut self, page: StudioPageId) {
        if self.active_page != page {
            let prev = self.active_page;
            self.active_page = page;
            if prev == StudioPageId::MotionLab {
                self.lab_player_playing = false;
                self.lab_click_pulse_rem_s = 0.0;
                self.lab_dragging = false;
                self.lab_free_lens_last_drag = None;
                shell_ui::optical_lab::release_lab_gpu_resources();
                crate::pages::motion_lab::clear_plot_caches();
            } else if prev == StudioPageId::Overview {
                crate::bench::clear_bench_caches();
            }
            self.dismiss_all_page_overlays();
            self.focus.blur();
            self.sync_all_focus();
            // Keep `studio-stage` under `El::instant_changes()` for this route-switch commit so
            // `stage-body-{prev}` unmounts immediately (0 exiting nodes, 0 cross-fade, 0 icon ghost)
            // while the left sidebar selection pill outside `studio-stage` keeps its smooth spring.
            self.route_cut_frames = 2;
            let _ = macos_kit::optical::invalidate_backdrop_caches();
            self.backdrop_invalidation_epoch =
                shell_ui::optical_lab::invalidate_optical_backdrop_caches(self.theme.dark);
        }
    }

    /// Interactive sidebar route-switch handler: performs an atomic `0 ms` right-stage switch,
    /// immediately resets stage scroll (`scroll_y = 0.0`), clears focus & transient overlays,
    /// invalidates optical backdrop caches, and schedules a one-shot wake to re-enable in-page
    /// springs after the cut frame.
    pub fn select_page_tx(&mut self, page: StudioPageId, tx: &mut Tx) {
        tx.stop_scroll("studio-stage-scroll");
        tx.scroll_to_y("studio-stage-scroll", 0.0);
        self.set_widget_focus_tx(None, tx);
        if self.active_page != page {
            self.select_page(page);
            tx.wake_after(std::time::Duration::ZERO);
        }
    }

    /// Default resting position for each Optical Lab specimen so lenses sit cleanly on-stage.
    #[inline]
    pub fn lab_default_position(kind: LabSpecimenKind) -> f32 {
        match kind {
            LabSpecimenKind::Switch => 1.0,
            LabSpecimenKind::Slider => 0.68,
            LabSpecimenKind::CenterSlider => 0.36,
            LabSpecimenKind::Segmented => 1.0,
            LabSpecimenKind::SearchField
            | LabSpecimenKind::TextField
            | LabSpecimenKind::GlassButton
            | LabSpecimenKind::Popover12Way
            | LabSpecimenKind::FloatingBar
            | LabSpecimenKind::FreeLens => 0.5,
        }
    }

    /// Current normalized position matching the active real interactive specimen on stage.
    #[inline]
    pub fn lab_live_specimen_pos(&self, kind: LabSpecimenKind) -> f32 {
        match kind {
            LabSpecimenKind::Switch => if self.lab_switch_on { 1.0 } else { 0.0 },
            LabSpecimenKind::Slider => self.lab_slider_val.clamp(0.0, 1.0),
            LabSpecimenKind::CenterSlider => self.lab_center_slider_val.clamp(-1.0, 1.0),
            LabSpecimenKind::Segmented => (self.lab_segmented_idx.min(2)) as f32,
            LabSpecimenKind::FloatingBar => self.lab_player_progress.clamp(0.0, 1.0),
            LabSpecimenKind::SearchField
            | LabSpecimenKind::TextField
            | LabSpecimenKind::GlassButton
            | LabSpecimenKind::Popover12Way
            | LabSpecimenKind::FreeLens => 0.5,
        }
    }

    /// Pushes `self.lab_spec` immediately into `self.lab_specs_by_kind` and `self.optical_bank`
    /// so every live `macos-kit` component renders with the Optical Lab's parameters in real time.
    pub fn sync_lab_spec_to_kit(&mut self) {
        self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        self.optical_bank.set(self.lab_spec);
    }

    /// Loads persisted `%APPDATA%\rune-mac-shell\motion_config.json` optical presets on interactive
    /// GUI startup (kept strictly out of deterministic headless `StudioState::new()`).
    pub fn load_saved_optical_presets_from_disk(&mut self) {
        let Some(path) = MotionConfig::default_config_path() else {
            return;
        };
        if !path.is_file() {
            return;
        }
        let cfg = MotionConfig::load_from_disk_or_default(&path);
        for (slug, saved) in &cfg.optical_presets {
            if let Some(kind) = OpticalComponentKind::from_slug(slug) {
                self.lab_specs_by_kind[kind.index()] = *saved;
                self.optical_bank.set(*saved);
                if kind == self.lab_specimen {
                    let prev_lock = self.lab_spec.physics.active_lock;
                    let mut cur = *saved;
                    cur.physics.active_lock = prev_lock;
                    self.lab_spec = cur;
                }
            }
        }
    }

    /// Switches the Optical & Physics Lab specimen while preserving prior edits per component
    /// family and inheriting the user's current `active_lock` & `time_scale`.
    pub fn select_lab_specimen(&mut self, kind: LabSpecimenKind) {
        if self.lab_specimen != kind {
            self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        }
        let prev_lock = self.lab_spec.physics.active_lock;
        let prev_ts = self.lab_spec.physics.time_scale;
        let mut preset = self.lab_specs_by_kind[kind.index()];
        preset.kind = kind;
        preset.physics.active_lock = prev_lock;
        preset.physics.time_scale = prev_ts;
        self.lab_specimen = kind;
        self.lab_spec = preset;
        let pos = self.lab_live_specimen_pos(kind);
        let active = prev_lock.unwrap_or(0.0);
        self.lab_osc = DualSpringOscilloscope::new(pos, active);
        if kind == LabSpecimenKind::FreeLens {
            self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
        }
        self.lab_jelly.reset();
        self.lab_free_lens_offset = [0.0, 0.0];
        self.lab_free_lens_last_drag = None;
        self.lab_free_lens_drag_vel = [0.0, 0.0];
        self.lab_loupe_focus = None;
        self.lab_dragging = false;
        self.lab_slider_dragging = false;
        self.lab_center_slider_dragging = false;
        self.lab_click_pulse_rem_s = 0.0;
        self.lab_backdrop_menu_open = false;
    }

    /// Resets every optical & physics parameter of the active specimen back to its official preset
    /// and clears its live override in `macos-kit`'s registry.
    pub fn reset_lab_to_preset(&mut self) {
        let prev_lock = self.lab_spec.physics.active_lock;
        let mut preset =
            ComponentTuningSpec::official_preset(self.lab_specimen, self.theme.control_size);
        preset.physics.active_lock = prev_lock;
        self.lab_spec = preset;
        self.lab_specs_by_kind[self.lab_specimen.index()] = preset;
        self.optical_bank.reset(self.lab_specimen, self.theme.control_size);
        self.lab_jelly.reset();
        self.lab_loupe_focus = None;
        self.lab_free_lens_offset = [0.0, 0.0];
        if self.lab_specimen == LabSpecimenKind::FreeLens {
            self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
        }
        let msg = self
            .theme
            .tr("Reset to official preset", "已重置为原厂预设")
            .to_owned();
        self.set_lab_toast(msg);
    }

    /// Sets `Active Lens Lock` (`None = Auto`, `Some(0.5)`, `Some(1.0)`) and drives `active_spring`.
    pub fn set_lab_active_lock(&mut self, lock: Option<f32>) {
        self.lab_spec.physics.active_lock = lock;
        self.lab_specs_by_kind[self.lab_specimen.index()] = self.lab_spec;
        let target = lock.unwrap_or(if self.lab_dragging { 1.0 } else { 0.0 });
        self.lab_osc
            .active_spring
            .set_target_with_motion(target, self.theme.reduce_motion);
    }

    /// Triggers immediate interactive `MacSwitch` click toggle + autonomous spring & lens pulse.
    pub fn trigger_lab_switch_toggle(&mut self, next_on: bool) {
        self.lab_switch_on = next_on;
        let target = if next_on { 1.0 } else { 0.0 };
        self.lab_osc
            .trigger_click_transit(target, &self.lab_spec.physics, self.theme.reduce_motion);
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers immediate interactive `MacSegmentedControl` selection + autonomous spring & lens pulse.
    pub fn trigger_lab_segmented_select(&mut self, idx: usize) {
        let clamped = idx.min(2);
        self.lab_segmented_idx = clamped;
        self.lab_osc.trigger_click_transit(
            clamped as f32,
            &self.lab_spec.physics,
            self.theme.reduce_motion,
        );
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers immediate interactive Glass Button / Field submit pulse + autonomous lens bloom.
    pub fn trigger_lab_button_pulse(&mut self) {
        self.lab_button_clicks = self.lab_button_clicks.saturating_add(1);
        let target = if self.lab_osc.pos_spring.target >= 0.5 {
            0.0
        } else {
            1.0
        };
        self.lab_osc
            .trigger_click_transit(target, &self.lab_spec.physics, self.theme.reduce_motion);
        if self.lab_spec.physics.active_lock.is_none() && !self.theme.reduce_motion {
            self.lab_click_pulse_rem_s = 0.14;
        }
    }

    /// Triggers `[ ▶ Auto Flick ]` standard synthetic flick or 2D jelly toss test.
    pub fn trigger_lab_auto_flick(&mut self) {
        match self.lab_specimen {
            LabSpecimenKind::FreeLens => {
                self.lab_jelly
                    .trigger_auto_toss(&self.lab_spec.physics, self.theme.reduce_motion);
                self.lab_free_lens_offset = self.lab_jelly.offset_dip();
                self.lab_osc.reset_for_custom_telemetry(1.0, 1.0, 1.0);
            }
            LabSpecimenKind::Switch => {
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
                self.lab_switch_on = self.lab_osc.flick.to_pos >= 0.5;
            }
            LabSpecimenKind::Segmented => {
                let next = (self.lab_segmented_idx + 1) % 3;
                self.trigger_lab_segmented_select(next);
            }
            LabSpecimenKind::FloatingBar => {
                self.lab_player_playing = true;
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
            }
            _ => {
                self.lab_osc
                    .trigger_auto_flick(&self.lab_spec.physics, self.theme.reduce_motion);
            }
        }
    }

    /// Records a click on a single tuning rack row and resets that single param on double-click
    /// (`<= 420ms` between clicks — Dimension D2).
    pub fn handle_lab_param_row_click(&mut self, param: LabParamId) -> bool {
        let now = self.wall_clock_secs;
        let is_double = matches!(
            self.lab_last_param_click,
            Some((prev, prev_t)) if prev == param && (now - prev_t).abs() <= 0.42
        );
        if is_double {
            self.lab_spec
                .reset_param_to_preset(param, self.theme.control_size);
            self.sync_lab_spec_to_kit();
            self.lab_last_param_click = None;
            let msg = self
                .theme
                .tr("Parameter reset to default", "单项参数已复位默认值")
                .to_owned();
            self.set_lab_toast(msg);
            true
        } else {
            self.lab_last_param_click = Some((param, now));
            false
        }
    }

    /// Shows a lightweight inline checkmark toast in the Optical Lab bar.
    pub fn set_lab_toast(&mut self, msg: String) {
        self.lab_toast = Some((msg, self.wall_clock_secs));
    }

    /// Persists `self.lab_spec` cleanly into `%APPDATA%\rune-mac-shell\motion_config.json`.
    pub fn save_lab_preset_to_motion_config(&mut self) -> Result<std::path::PathBuf, String> {
        let path = MotionConfig::default_config_path()
            .ok_or_else(|| "APPDATA path unavailable".to_owned())?;
        MotionConfig::upsert_optical_preset_to_disk(&path, &self.lab_spec)?;
        let msg = self
            .theme
            .tr("Saved to motion_config.json", "已热写入 motion_config.json")
            .to_owned();
        self.set_lab_toast(msg);
        Ok(path)
    }

    /// Builds the 2-pass offscreen GPU [`LabRenderRequest`] representing the live Optical Lab frame.
    pub fn lab_render_request(&self) -> LabRenderRequest {
        let transient_lens_only = matches!(
            self.lab_specimen,
            LabSpecimenKind::Switch
                | LabSpecimenKind::Slider
                | LabSpecimenKind::CenterSlider
                | LabSpecimenKind::Segmented
        );
        let active_presence = self
            .lab_spec
            .physics
            .active_lock
            .unwrap_or(if transient_lens_only {
                self.lab_osc.active_spring.value
            } else {
                1.0
            })
            .clamp(0.0, 1.0);
        let is_free = self.lab_specimen == LabSpecimenKind::FreeLens;
        let vel_stretch = if is_free || self.theme.reduce_motion {
            1.0
        } else {
            1.0 + (self.lab_osc.pos_spring.velocity.abs()
                * 0.08
                * self.lab_spec.physics.velocity_stretch)
                .clamp(0.0, 0.16)
        };
        let (free_offset, jelly_deform, merge_orb_dip) = if is_free {
            (
                self.lab_jelly.offset_dip(),
                self.lab_jelly.deform_uniform(self.theme.reduce_motion),
                self.lab_jelly.anchor_orb_dip(&self.lab_spec.physics),
            )
        } else {
            (
                self.lab_free_lens_offset,
                [1.0, 1.0, 0.0, 0.0],
                None,
            )
        };
        LabRenderRequest {
            specimen: self.lab_specimen,
            backdrop: self.lab_backdrop,
            optical: self.lab_spec.optical,
            debug_view: self.lab_debug_view,
            dark_mode: self.theme.dark,
            reduce_transparency: self.theme.reduce_transparency,
            position: self.lab_osc.pos_spring.value,
            active_presence,
            lens_expand_scale: self.lab_spec.physics.lens_expand_scale,
            velocity_stretch_x: vel_stretch,
            free_lens_offset_dip: free_offset,
            jelly_deform,
            merge_orb_dip,
            loupe_focus_dip: self.lab_loupe_focus,
            popover_side: self.lab_popover_side,
            popover_align: self.lab_popover_align,
            scale: 1,
        }
    }

    /// Synchronizes every `TextEdit` across the sidebar, Inputs page, Optical Lab, and modal/inline
    /// `SaveDialog`s against the single global [`FocusManager`] so at most ONE control holds focus.
    pub fn sync_all_focus(&mut self) {
        self.search_edit.focused = self.focus.is_focused("studio-sidebar-search");
        self.demo_rest_edit.focused = self.focus.is_focused("inp-demo-rest");
        self.demo_hover_edit.focused = self.focus.is_focused("inp-demo-hover");
        self.demo_solid_edit.focused = self.focus.is_focused("inp-demo-focus-solid");
        self.demo_breath_edit.focused = self.focus.is_focused("inp-demo-focus-breath");
        self.text_edit.focused = self.focus.is_focused("inp-text");
        self.secure_edit.focused = self.focus.is_focused("inp-secure");
        self.search_content_edit.focused = self.focus.is_focused("inp-search-content");
        self.search_demo_edit.focused = self.focus.is_focused("inp-search-pill");
        self.search_dialog_edit.focused = self.focus.is_focused("inp-search-rect");
        self.combo_edit.focused = self.focus.is_focused("inp-combo");
        self.lab_search_edit.focused = self.focus.is_focused("lab-live-search");
        self.lab_input_edit.focused = self.focus.is_focused("lab-live-textfield");
        self.modal_save_dialog.sync_focus(&self.focus);
        self.inline_save_dialog.sync_focus(&self.focus);
    }

    /// Synchronizes modal & inline `SaveDialog` (and all studio text fields) with [`FocusManager`].
    pub fn sync_dialog_focus(&mut self) {
        self.sync_all_focus();
    }

    /// Returns `true` strictly when the currently focused widget in [`FocusManager`] is a text
    /// input field (never for `MacTable`, `MacList`, or `MacOutlineView`).
    pub fn is_any_text_field_focused(&self) -> bool {
        let Some(id) = self.focus.focused().map(|w| w.as_str()) else {
            return false;
        };
        matches!(
            id,
            "studio-sidebar-search"
                | "inp-demo-rest"
                | "inp-demo-hover"
                | "inp-demo-focus-solid"
                | "inp-demo-focus-breath"
                | "inp-text"
                | "inp-secure"
                | "inp-search-content"
                | "inp-search-pill"
                | "inp-search-rect"
                | "inp-combo"
                | "lab-live-search"
                | "lab-live-textfield"
        ) || id == self.modal_save_dialog.filename_id().as_str()
            || id == self.modal_save_dialog.tags_id().as_str()
            || id == self.inline_save_dialog.filename_id().as_str()
            || id == self.inline_save_dialog.tags_id().as_str()
    }

    /// Moves window-wide exclusive focus to `widget_id` (or blurs when `None`), synchronizes all
    /// `TextEdit` focus flags, and arms the `500 ms` solid caret window when focusing a text field.
    pub fn set_widget_focus(&mut self, widget_id: Option<&str>) {
        let changed = match widget_id {
            Some(id) => self.focus.focus(id),
            None => self.focus.blur(),
        };
        self.sync_all_focus();
        if self.is_any_text_field_focused() {
            if changed {
                self.caret_blink.notify_activity();
                self.caret_was_solid = true;
            }
        } else {
            self.caret_was_solid = true;
        }
    }

    /// `Tx`-aware exclusive focus setter: updates the single global [`FocusManager`], syncs every
    /// `TextEdit::focused` flag, and immediately calls `tx.blur()` when releasing focus (`None`)
    /// so Rune's underlying text input focus and caret never outlive model focus.
    pub fn set_widget_focus_tx(&mut self, widget_id: Option<&str>, tx: &mut Tx) {
        self.set_widget_focus(widget_id);
        if widget_id.is_none() {
            tx.blur();
        }
    }

    /// Closes all transient dropdown menus / popovers on the Inputs & Steppers page.
    pub fn close_inputs_popups(&mut self) {
        self.combo_open = false;
        self.popup_open = false;
        self.popup_chevron_open = false;
        self.pulldown_open = false;
        self.well_open = false;
    }

    /// Counts how many `TextEdit` models across the entire Studio window currently have
    /// `focused == true` (must NEVER exceed `1` under Global Single-Responder Exclusivity).
    pub fn focused_text_edit_count(&self) -> usize {
        let edits = [
            self.search_edit.focused,
            self.demo_rest_edit.focused,
            self.demo_hover_edit.focused,
            self.demo_solid_edit.focused,
            self.demo_breath_edit.focused,
            self.text_edit.focused,
            self.secure_edit.focused,
            self.search_content_edit.focused,
            self.search_demo_edit.focused,
            self.search_dialog_edit.focused,
            self.combo_edit.focused,
            self.lab_search_edit.focused,
            self.lab_input_edit.focused,
            self.modal_save_dialog.filename.focused,
            self.modal_save_dialog.tags.focused,
            self.inline_save_dialog.filename.focused,
            self.inline_save_dialog.tags.focused,
        ];
        edits.into_iter().filter(|&f| f).count()
    }

    /// Cycles focus (`Tab` / `Shift+Tab`) between fields of the active Save Dialog, Inputs page,
    /// or Chrome & Containers data lists (`MacTable` / `MacList` / `MacOutlineView`).
    pub fn cycle_dialog_focus(&mut self, backwards: bool) -> bool {
        let order: Vec<String> = if self.active_overlay == OverlayKind::SaveDialog {
            vec![
                self.modal_save_dialog.filename_id().as_str().to_owned(),
                self.modal_save_dialog.tags_id().as_str().to_owned(),
            ]
        } else if self.active_page == StudioPageId::Overlays {
            vec![
                self.inline_save_dialog.filename_id().as_str().to_owned(),
                self.inline_save_dialog.tags_id().as_str().to_owned(),
            ]
        } else if self.active_page == StudioPageId::Inputs {
            vec![
                "inp-text".to_owned(),
                "inp-secure".to_owned(),
                "inp-search-content".to_owned(),
                "inp-search-pill".to_owned(),
                "inp-search-rect".to_owned(),
                "inp-combo".to_owned(),
            ]
        } else if self.active_page == StudioPageId::Containers {
            vec![
                "cont-table".to_owned(),
                "cont-list".to_owned(),
                "cont-outline".to_owned(),
            ]
        } else {
            return false;
        };
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        let moved = self.focus.focus_cycle(&refs, backwards).is_some();
        self.sync_all_focus();
        if moved && self.is_any_text_field_focused() {
            self.caret_blink.notify_activity();
            self.caret_was_solid = true;
        }
        moved
    }

    /// `Tx`-aware variant of [`Self::cycle_dialog_focus`] that also routes Rune's runtime keyboard
    /// focus to the newly focused widget so typing and arrow keys follow immediately.
    pub fn cycle_dialog_focus_tx(&mut self, backwards: bool, tx: &mut Tx) -> bool {
        if !self.cycle_dialog_focus(backwards) {
            return false;
        }
        if let Some(id) = self.focus.focused().map(|w| w.as_str().to_owned()) {
            tx.focus(id, false);
        }
        true
    }

    /// Monotonic scaled clock in milliseconds for tooltip warmup & dwell timers.
    #[inline]
    pub fn clock_ms(&self) -> u64 {
        (self.scaled_clock_secs.max(0.0) * 1000.0).round() as u64
    }

    /// Records live window dimensions (`width_dip × height_dip`), auto-collapses the right
    /// Inspector below `1360pt`, and syncs active (non-dismissing) viewport anchors for both
    /// [`Self::notification_lane`] and [`Self::system_hud_slot`].
    pub fn on_window_size_changed(&mut self, width_dip: f32, height_dip: f32) -> bool {
        if !width_dip.is_finite() || width_dip <= 100.0 {
            return false;
        }
        let next_h = if height_dip.is_finite() && height_dip > 100.0 {
            height_dip
        } else {
            self.window_height
        };
        let size_changed = (self.window_width - width_dip).abs() > 0.25
            || (self.window_height - next_h).abs() > 0.25;
        self.window_width = width_dip;
        self.window_height = next_h;
        if size_changed {
            self.notification_lane.sync_viewport(
                self.window_width,
                self.window_height,
                STUDIO_TOPBAR_HEIGHT_DIP,
            );
            self.system_hud_slot.sync_viewport(
                self.window_width,
                self.window_height,
                STUDIO_TOPBAR_HEIGHT_DIP,
            );
        }
        if width_dip < INSPECTOR_AUTO_COLLAPSE_WIDTH_DIP
            && self.inspector_user_override.is_none()
            && self.inspector_open
        {
            self.inspector_open = false;
            return true;
        }
        size_changed
    }

    /// Triggers a live top-right Notification Banner exclusively in Channel A
    /// (`NotificationLane`). Never evicts or mutates Channel B (`SystemHudSlot`).
    pub fn trigger_notification(&mut self) -> OverlayInstanceId {
        let payload = StudioNotificationPayload {
            title_en: "Export Complete",
            title_zh: "导出已完成",
            body_en: "Tahoe-27.tokens.json was saved to Documents.",
            body_zh: "Tahoe-27.tokens.json 已存储至文稿。",
            timestamp_en: "now",
            timestamp_zh: "刚刚",
            stacked: self.overlay_notif_stacked,
            thumbnail: self.overlay_notif_thumbnail,
        };
        let est_h = NOTIFICATION_H_DIP + if payload.stacked { 8.0 } else { 0.0 };
        let id = self.notification_lane.push(
            payload,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
            NOTIFICATION_W_DIP,
            est_h,
            Some(NOTIFICATION_DEFAULT_LIFETIME_SECS),
            self.theme.reduce_motion,
        );
        notify_overlay_opened();
        id
    }

    /// Dismisses a single live notification by its unique [`OverlayInstanceId`] strictly at its
    /// own frozen top-right rect.
    pub fn dismiss_notification(&mut self, id: OverlayInstanceId) -> bool {
        self.notification_lane.dismiss(id, self.theme.reduce_motion)
    }

    /// Updates measured height for an active (non-dismissing) notification banner.
    pub fn on_notification_layout(&mut self, id: OverlayInstanceId, measured_h: f32) -> bool {
        self.notification_lane.update_measured_height(
            id,
            measured_h,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
        )
    }

    /// Triggers a live bottom-center MiniHud exclusively in Channel B (`SystemHudSlot`).
    /// Replaces only same-kind HUD instances and NEVER touches or evicts `notification_lane`.
    pub fn trigger_system_hud(&mut self) -> OverlayInstanceId {
        let payload = StudioHudPayload {
            brightness: self.overlay_hud_brightness,
            level: self.overlay_hud_level,
            muted: self.overlay_hud_muted,
        };
        let id = self.system_hud_slot.show(
            payload,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
            MINI_HUD_WIDTH_DIP,
            MINI_HUD_SUBTITLE_HEIGHT_DIP,
            Some(SYSTEM_HUD_DEFAULT_LIFETIME_SECS),
            self.theme.reduce_motion,
        );
        notify_overlay_opened();
        id
    }

    /// Dismisses the active bottom-center MiniHud strictly at its frozen bottom-center rect.
    pub fn dismiss_system_hud(&mut self) -> bool {
        self.system_hud_slot.dismiss(self.theme.reduce_motion)
    }

    /// Updates measured dimensions for an active (non-dismissing) system HUD.
    pub fn on_system_hud_layout(
        &mut self,
        id: OverlayInstanceId,
        measured_w: f32,
        measured_h: f32,
    ) -> bool {
        self.system_hud_slot.update_measured_size(
            id,
            measured_w,
            measured_h,
            self.window_width,
            self.window_height,
            STUDIO_TOPBAR_HEIGHT_DIP,
        )
    }

    /// Toggles the right Inspector explicitly from the topbar button.
    pub fn toggle_inspector(&mut self) {
        self.inspector_open = !self.inspector_open;
        self.inspector_user_override = Some(self.inspector_open);
    }

    /// Records a real layout bounding box for trigger/menu/popover anchoring.
    pub fn record_anchor(&mut self, key: &str, rect: [f32; 4]) {
        self.anchors.record(key, rect);
    }

    /// Returns whether the live `MacTooltip` is currently visible (either via `650ms` hover
    /// warmup OR immediate click demonstration).
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.tooltip_demo_open
            || self.active_overlay == OverlayKind::Tooltip
            || self.tooltip_pool.visible_target() == Some("ov-trig-tooltip")
    }

    /// Total count of currently mounted floating overlays across both Z planes and isolated
    /// transient channels (`NotificationLane` + `SystemHudSlot`).
    pub fn active_overlay_count(&self) -> usize {
        let mut count = usize::from(self.active_overlay != OverlayKind::None);
        if self.active_overlay != OverlayKind::Tooltip && self.is_tooltip_visible() {
            count += 1;
        }
        if self.modal_save_dialog.open_popup.is_some() {
            count += 1;
        }
        if self.inline_save_dialog.open_popup.is_some() {
            count += 1;
        }
        if self.active_overlay == OverlayKind::Menu && self.popup_menu.open_submenu_id.is_some() {
            count += 1;
        }
        if self.inline_menu.open_submenu_id.is_some() {
            count += 1;
        }
        count += self.notification_lane.active_count();
        count += usize::from(self.system_hud_slot.has_active());
        count
    }

    /// Returns `true` when any transient overlay, popup menu, submenu, tooltip, notification, HUD,
    /// or dropdown is open.
    pub fn has_open_transient_overlay(&self) -> bool {
        self.lab_backdrop_menu_open
            || self.combo_open
            || self.popup_open
            || self.popup_chevron_open
            || self.pulldown_open
            || self.well_open
            || self.modal_save_dialog.open_popup.is_some()
            || self.inline_save_dialog.open_popup.is_some()
            || self.popup_menu.open_submenu_id.is_some()
            || self.inline_menu.open_submenu_id.is_some()
            || self.tooltip_demo_open
            || self.active_overlay != OverlayKind::None
            || self.notification_lane.has_active()
            || self.system_hud_slot.has_active()
    }

    /// Returns `true` when the currently focused control is a `MacSearchField` with non-empty text
    /// so its dual-stage `Escape` clears text while preserving focus before root blur runs.
    pub fn focused_search_has_text(&self) -> bool {
        match self.focus.focused().map(|w| w.as_str()) {
            Some("studio-sidebar-search") => !self.search_edit.text.is_empty(),
            Some("inp-search-content") => !self.search_content_edit.text.is_empty(),
            Some("inp-search-pill") => !self.search_demo_edit.text.is_empty(),
            Some("inp-search-rect") => !self.search_dialog_edit.text.is_empty(),
            Some("lab-live-search") => !self.lab_search_edit.text.is_empty(),
            _ => false,
        }
    }

    /// Layer-by-layer `Escape` dismissal: closes the topmost transient popup/submenu first, then
    /// active tooltip/overlay/modal, and finally blurs focused inputs/lists.
    pub fn dismiss_topmost_overlay(&mut self) -> bool {
        if self.lab_backdrop_menu_open {
            self.lab_backdrop_menu_open = false;
            return true;
        }
        if self.combo_open
            || self.popup_open
            || self.popup_chevron_open
            || self.pulldown_open
            || self.well_open
        {
            self.combo_open = false;
            self.popup_open = false;
            self.popup_chevron_open = false;
            self.pulldown_open = false;
            self.well_open = false;
            return true;
        }
        if self.modal_save_dialog.close_popup() {
            return true;
        }
        if self.inline_save_dialog.close_popup() {
            return true;
        }
        if self.popup_menu.open_submenu_id.take().is_some() {
            self.popup_menu.safe_triangle = None;
            return true;
        }
        if self.inline_menu.open_submenu_id.take().is_some() {
            self.inline_menu.safe_triangle = None;
            return true;
        }
        if self.tooltip_demo_open {
            self.tooltip_demo_open = false;
            if self.active_overlay == OverlayKind::Tooltip {
                self.active_overlay = OverlayKind::None;
            }
            return true;
        }
        if self.active_overlay != OverlayKind::None {
            if self.active_overlay == OverlayKind::Sheet {
                self.overlay_sheet_motion
                    .set_open(false, self.theme.reduce_motion);
            }
            if self.active_overlay == OverlayKind::Menu {
                self.popup_menu.reset_transient();
            }
            self.active_overlay = OverlayKind::None;
            return true;
        }
        if self.system_hud_slot.dismiss(self.theme.reduce_motion) {
            return true;
        }
        if self
            .notification_lane
            .dismiss_latest(self.theme.reduce_motion)
        {
            return true;
        }
        if self.focus.blur() {
            self.sync_all_focus();
            self.caret_was_solid = true;
            return true;
        }
        false
    }

    /// Opens or closes a `SaveDialog`'s `Pop-Up Button` menu while closing the sibling dialog's
    /// popup so only one dropdown menu floats in `TopmostFloatingLayer` at a time.
    pub fn toggle_save_dialog_popup(&mut self, is_modal: bool, kind: SaveDialogPopupKind) {
        if is_modal {
            self.inline_save_dialog.close_popup();
            self.modal_save_dialog.toggle_popup(kind);
        } else {
            self.modal_save_dialog.close_popup();
            self.inline_save_dialog.toggle_popup(kind);
        }
    }

    /// Toggles Dark/Light mode programmatically and keeps swatch/preview states coherent without
    /// spawning off-page animations.
    pub fn set_dark(&mut self, dark: bool) {
        self.theme.dark = dark;
        self.theme_toggle_transition.snap_idle();
        let polarity = if dark {
            MenuBarPolarity::OverDark
        } else {
            MenuBarPolarity::OverLight
        };
        // Snap off-page MenuBar polarity preview immediately so toggling theme never triggers a
        // phantom ~500ms background GPU wake loop when no MenuBar polarity preview is mounted.
        self.motion_menubar_polarity.set_polarity(polarity, true);
    }

    /// Interactive click handler for `"tb-theme-toggle"`: toggles Dark/Light mode immediately,
    /// snaps Rune theme color interpolation via `tx.color_motion(Spring::NONE)` (zero grey fade),
    /// and starts the deterministic two-phase `80ms + 80ms` (`160ms`) Sun/Moon swap.
    pub fn toggle_dark_with_transition(&mut self, tx: &mut Tx) {
        let from_dark = self.theme.dark;
        let to_dark = !from_dark;
        self.set_dark(to_dark);
        self.theme_toggle_transition
            .start(from_dark, to_dark, self.theme.reduce_motion);
        tx.color_motion(Spring::NONE);
        if self.theme_toggle_transition.is_active() {
            self.last_poll_secs = Some(self.wall_clock_secs);
            tx.wake_after(std::time::Duration::ZERO);
        }
    }

    /// Resolves the topmost isolated Sun/Moon icon overlay for `"tb-theme-toggle"` at the current
    /// phase of [`Self::theme_toggle_transition`].
    pub fn theme_toggle_icon_overlay(&self) -> ToolbarIslandIconOverlay {
        let sample = self.theme_toggle_transition.sample(self.theme.dark);
        let glyph = if sample.glyph_dark {
            &MacIcon::SUN
        } else {
            &MacIcon::MOON
        };
        let polarity_palette = MacTheme::light()
            .with_dark(sample.color_dark)
            .with_high_contrast(self.theme.high_contrast)
            .palette();
        let color = if self.window_active {
            polarity_palette.label_primary
        } else {
            polarity_palette.label_tertiary
        };
        ToolbarIslandIconOverlay {
            glyph,
            color,
            opacity: sample.opacity,
            scale: sample.scale,
        }
    }

    /// Switches stage backdrop (`Vivid / White / Dark / Split`).
    pub fn set_backdrop(&mut self, backdrop: StudioBackdrop) {
        self.backdrop = backdrop;
    }

    /// Returns whether `Option/Alt` alternate menu items are currently active.
    #[inline]
    pub fn menu_alt_active(&self) -> bool {
        self.option_alt_held || self.overlay_menu_alt_override
    }

    /// Triggers a `MacMenu` 190ms click-confirmation flash for `action_id`.
    pub fn trigger_menu_flash(&mut self, action_id: &str) {
        let mut flash = MenuConfirmFlashState::start(action_id, self.theme.reduce_motion);
        let _ = flash.advance(self.scaled_clock_secs);
        self.overlay_menu_flash = Some(flash);
    }

    /// Returns `true` when any Studio animation or timer still requires display-refresh wakeups.
    pub fn has_active_animations(&self) -> bool {
        self.theme_toggle_transition.is_active()
            || !self.lab_osc.is_idle_settled()
            || !self.lab_jelly.is_idle_settled()
            || self.lab_click_pulse_rem_s > 0.0
            || (self.lab_player_playing
                && self.active_page == StudioPageId::MotionLab
                && self.lab_specimen == LabSpecimenKind::FloatingBar)
            || self.overlay_menu_flash.is_some()
            || (self.tooltip_hovered && self.tooltip_pool.visible_target().is_none())
            || !self.overlay_sheet_motion.is_settled()
            || !self.motion_menubar_polarity.is_settled()
            || self.container_split_state.is_animating()
            || !self.motion_dock.is_settled()
            || !self.motion_spring_probe.settled
            || self.notification_lane.needs_poll()
            || self.system_hud_slot.needs_poll()
            || (self.progress_auto && self.active_page == StudioPageId::Progress)
    }

    /// Advances all custom `AnalyticSpring1D` physics and confirmation flashes with time scaling.
    #[allow(clippy::too_many_lines)]
    pub fn poll(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        let prev = self.last_poll_secs.replace(now_secs);
        let raw_dt = match prev {
            Some(p) if now_secs >= p => (now_secs - p).min(0.05) as f32,
            _ => 0.0,
        };
        self.wall_clock_secs = now_secs;
        let scale = self.effective_time_scale();
        let dt = raw_dt * scale;
        self.scaled_clock_secs += f64::from(dt);

        let mut changed = false;

        if self
            .theme_toggle_transition
            .step(raw_dt, self.theme.reduce_motion)
        {
            changed = true;
        }

        if self.lab_click_pulse_rem_s > 0.0 {
            let pulse_dt = raw_dt * self.lab_spec.physics.time_scale.clamp(0.0, 4.0);
            if pulse_dt > 0.0 {
                self.lab_click_pulse_rem_s = (self.lab_click_pulse_rem_s - pulse_dt).max(0.0);
                if self.lab_click_pulse_rem_s <= 0.0
                    && self.lab_spec.physics.active_lock.is_none()
                    && !self.lab_dragging
                {
                    self.lab_osc
                        .active_spring
                        .set_target_with_motion(0.0, self.theme.reduce_motion);
                }
                changed = true;
            }
        }

        // Optical & Physics Lab dual-spring + FreeLens 2D jelly + 120Hz oscilloscope polling:
        // Strictly returns `false` once all springs & gestures settle (Dimension A3: 0 fps idle).
        if self
            .lab_osc
            .step(raw_dt, &self.lab_spec.physics, self.theme.reduce_motion)
        {
            changed = true;
            if self.lab_osc.flick.active {
                match self.lab_specimen {
                    LabSpecimenKind::Switch => {
                        self.lab_switch_on = self.lab_osc.pos_spring.target >= 0.5;
                    }
                    LabSpecimenKind::Slider => {
                        self.lab_slider_val = self.lab_osc.pos_spring.value.clamp(0.0, 1.0);
                    }
                    LabSpecimenKind::CenterSlider => {
                        self.lab_center_slider_val = self.lab_osc.pos_spring.value.clamp(-1.0, 1.0);
                    }
                    _ => {}
                }
            }
        }
        if self
            .lab_jelly
            .step(raw_dt, &self.lab_spec.physics, self.theme.reduce_motion)
        {
            changed = true;
            self.lab_free_lens_offset = self.lab_jelly.offset_dip();
            if self.lab_specimen == LabSpecimenKind::FreeLens {
                let [sx, sy, _, _] = self.lab_jelly.deform_uniform(self.theme.reduce_motion);
                let press = if self.theme.reduce_motion {
                    1.0
                } else {
                    self.lab_jelly.press_scale.value
                };
                let over_pct = ((sx - 1.0).abs().max((sy - 1.0).abs())) * 100.0;
                self.lab_osc.record_custom_sample(
                    raw_dt,
                    self.lab_spec.physics.time_scale,
                    sx,
                    press,
                    sy,
                    over_pct,
                    self.lab_jelly.is_idle_settled(),
                );
            }
        }

        if self.lab_player_playing
            && self.active_page == StudioPageId::MotionLab
            && self.lab_specimen == LabSpecimenKind::FloatingBar
            && raw_dt > 0.0
        {
            let ts = self.lab_spec.physics.time_scale.clamp(0.0, 4.0);
            if ts > 0.0 {
                self.lab_player_progress = (self.lab_player_progress + raw_dt * 0.07 * ts) % 1.0;
                self.lab_osc.pos_spring.snap(self.lab_player_progress);
                changed = true;
            }
        }

        if let Some(mut flash) = self.overlay_menu_flash.take() {
            if let Some(done_id) = flash.advance(self.scaled_clock_secs) {
                self.overlay_menu_last_action = format!("Committed: {done_id}");
                self.active_overlay = OverlayKind::None;
                changed = true;
            } else {
                self.overlay_menu_flash = Some(flash);
                if dt > 0.0 {
                    changed = true;
                }
            }
        }

        // Advance isolated top popup MacMenu (`140ms` submenu dwell + `60ms` leaf confirmation blink).
        let (popup_active, popup_done) = self.popup_menu.poll(self.scaled_clock_secs);
        if let Some(done_id) = popup_done {
            self.overlay_menu_last_action = done_id;
            if self.active_overlay == OverlayKind::Menu {
                self.active_overlay = OverlayKind::None;
            }
            self.popup_menu.reset_transient();
            changed = true;
        } else if popup_active && dt > 0.0 {
            changed = true;
        }

        // Advance isolated persistent inline MacMenu (`140ms` dwell + blink; stays mounted!).
        let (inline_active, inline_done) = self.inline_menu.poll(self.scaled_clock_secs);
        if let Some(done_id) = inline_done {
            self.overlay_menu_last_action = done_id;
            changed = true;
        } else if inline_active && dt > 0.0 {
            changed = true;
        }

        // Advance `650ms` hover tooltip warmup pool.
        if self.tooltip_hovered {
            let prev_vis = self.tooltip_pool.visible_target().is_some();
            let now_ms = self.clock_ms();
            let now_vis = self.tooltip_pool.tick(now_ms).is_some();
            if now_vis != prev_vis {
                changed = true;
            }
        }

        if self
            .overlay_sheet_motion
            .step(dt, self.theme.reduce_motion)
        {
            changed = true;
        }
        if self.notification_lane.step(dt, self.theme.reduce_motion) {
            changed = true;
        }
        if self.system_hud_slot.step(dt, self.theme.reduce_motion) {
            changed = true;
        }
        if self
            .motion_menubar_polarity
            .step(dt, self.theme.reduce_motion)
        {
            changed = true;
        }
        if self.container_split_state.is_animating() {
            self.container_split_state.step(dt, self.theme.reduce_motion);
            changed = true;
        }
        if self.motion_dock.step(dt, self.theme.reduce_motion) {
            changed = true;
        }

        let custom = self.custom_spring();
        if self
            .motion_spring_probe
            .step_with_motion(custom, dt, self.theme.reduce_motion)
        {
            changed = true;
        }

        if self.progress_auto && self.active_page == StudioPageId::Progress && dt > 0.0 {
            self.progress_value += dt * 0.35;
            if self.progress_value > 1.0 {
                self.progress_value = 0.0;
            }
            changed = true;
        }

        // Decrement the atomic route-switch hard-cut window (`2 -> 1` on same-frame follow-up poll
        // so `studio-stage` keeps `.instant_changes()` during commit, then `1 -> 0` on the next
        // frame without calling `tx.instant()` so the sidebar selection pill spring runs freely).
        if self.route_cut_frames > 0 {
            self.route_cut_frames -= 1;
        }

        // Caret solid -> cosine-breathing handoff (`0.50 s` solid hold after typing/focus, then
        // Rune's GPU `Cycle` takes over with zero per-frame view rebuilds; strictly 0 wakeups when
        // unfocused, under `Reduce Motion`, or under deterministic `--snap` caret override).
        let text_focused = self.is_any_text_field_focused();
        let mut caret_wake: Option<std::time::Duration> = None;
        if text_focused && self.caret_blink.needs_redraw(true, self.theme.reduce_motion) {
            let now_inst = std::time::Instant::now();
            let is_solid = self.caret_blink.is_solid_at(now_inst);
            if self.caret_was_solid && !is_solid {
                self.caret_was_solid = false;
                changed = true;
            } else if is_solid {
                self.caret_was_solid = true;
                caret_wake = self.caret_blink.next_wake_delay_for_focus(
                    now_inst,
                    true,
                    self.theme.reduce_motion,
                );
            }
        } else {
            self.caret_was_solid = true;
        }

        // Keep Rune's display-refresh loop awake ONLY while animations/timers are active;
        // reset `last_poll_secs = None` when settled so the window returns strictly to 0 fps idle.
        let still_active =
            self.has_active_animations() || popup_active || inline_active || self.route_cut_frames > 0;
        if still_active {
            tx.wake_after(std::time::Duration::ZERO);
        } else if let Some(delay) = caret_wake {
            self.last_poll_secs = None;
            tx.wake_after(delay);
        } else {
            self.last_poll_secs = None;
        }

        if changed {
            tx.instant();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_registry_and_search_filter_cover_all_10_pages() {
        assert_eq!(StudioPageId::ALL.len(), 10);
        for page in StudioPageId::ALL {
            assert_eq!(StudioPageId::from_slug(page.slug()), Some(page));
        }
        assert_eq!(StudioPageId::from_slug("motion_lab"), Some(StudioPageId::MotionLab));
        assert_eq!(StudioPageId::filter_pages("").len(), 10);

        let lens_hits = StudioPageId::filter_pages("MagnifyLens");
        assert!(lens_hits.contains(&StudioPageId::Toggles));
        assert!(lens_hits.contains(&StudioPageId::Sliders));
        assert!(lens_hits.contains(&StudioPageId::MotionLab));

        let zh_hits = StudioPageId::filter_pages("鱼眼");
        assert_eq!(zh_hits, vec![StudioPageId::MotionLab]);
    }

    #[test]
    fn backdrop_time_scale_and_spring_parameters_resolve_cleanly() {
        for bd in StudioBackdrop::ALL {
            assert_eq!(StudioBackdrop::from_slug(bd.slug()), Some(bd));
        }
        assert_eq!(StudioBackdrop::from_slug("pure-white"), Some(StudioBackdrop::PureWhite));

        let mut st = StudioState::new();
        assert_eq!(st.time_scale_preset_index(), Some(2));
        st.select_time_scale_preset(0);
        assert_eq!(st.time_scale, 0.25);
        assert_eq!(st.effective_time_scale(), 0.25);

        st.theme.reduce_motion = true;
        assert_eq!(st.effective_time_scale(), 1.0);
        assert_eq!(st.custom_spring(), Spring::NONE);

        st.theme.reduce_motion = false;
        st.motion_spring_duration = 0.25;
        st.motion_spring_zeta = 0.80;
        let sp = st.custom_spring();
        assert!((sp.duration - 0.25).abs() < 1e-6);
        assert!((sp.zeta() - 0.80).abs() < 1e-5);
    }
}
