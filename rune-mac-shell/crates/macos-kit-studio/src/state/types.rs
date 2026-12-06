use macos_kit::MacLanguage;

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

/// Time scale presets exposed in the top toolbar and Motion Lab.
pub const TIME_SCALE_PRESETS: [f32; 4] = [0.25, 0.5, 1.0, 0.0];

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
    pub const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Overview => &macos_kit::icons::MacIcon::SPARKLES,
            Self::Foundations => &macos_kit::icons::MacIcon::SLIDERS_HORIZONTAL,
            Self::Buttons => &macos_kit::icons::MacIcon::BUTTON_CAPSULE,
            Self::Toggles => &macos_kit::icons::MacIcon::CHECKMARK_CIRCLE,
            Self::Sliders => &macos_kit::icons::MacIcon::SPEAKER_WAVE,
            Self::Inputs => &macos_kit::icons::MacIcon::TEXT_CURSOR_FIELD,
            Self::Progress => &macos_kit::icons::MacIcon::REFRESH,
            Self::Containers => &macos_kit::icons::MacIcon::SIDEBAR_LEFT,
            Self::Overlays => &macos_kit::icons::MacIcon::BELL,
            Self::MotionLab => &macos_kit::icons::MacIcon::OPTICAL_LENS,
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
/// [`StudioState::notification_lane`](super::StudioState::notification_lane).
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
/// [`StudioState::system_hud_slot`](super::StudioState::system_hud_slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudioHudPayload {
    pub brightness: bool,
    pub level: u8,
    pub muted: bool,
}
