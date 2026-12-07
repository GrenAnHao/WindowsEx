use rune::{Color, El, TextStyle, col, el, icon, row, spacer, text};

use crate::colors::{
    accent_blue_for, cc_telemetry_green, destructive_red_for, fg_disabled, fg_muted, fg_primary,
    fg_secondary, popover_card_border, popover_card_fill_accessible, popover_separator,
    warning_amber_for,
};
use crate::i18n::{I18nStrings, UiLocale};
use crate::tokens::{
    BATTERY_POPOVER_BAR_HEIGHT_DIP, BATTERY_POPOVER_HEIGHT_DIP, BATTERY_POPOVER_PAD_DIP,
    BATTERY_POPOVER_TILE_GAP_DIP, BATTERY_POPOVER_TILE_HEIGHT_DIP,
    BATTERY_POPOVER_TILE_RADIUS_DIP, BATTERY_POPOVER_WIDTH_DIP,
};

use super::icons::{BATTERY_HERO_BOLT_ICON, BATTERY_HERO_BOLT_KNOCKOUT_ICON};

/// Snapshot of battery health & real-time power flow rendered inside [`PopoverContent::Battery`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryPopoverState {
    pub locale: UiLocale,
    /// `false` while initial background sensor probe is still in flight (shows instant hero).
    pub sample_ready: bool,
    pub present: bool,
    pub on_ac: bool,
    pub charging: bool,
    pub discharging: bool,
    pub percent: Option<u8>,
    pub seconds_left: Option<u32>,
    pub capacity_mwh: Option<u32>,
    pub full_mwh: Option<u32>,
    pub design_mwh: Option<u32>,
    pub cycles: Option<u32>,
    pub cpu_mw: Option<u32>,
    pub gpu_mw: Option<u32>,
    pub gpu_asleep: bool,
    pub rest_mw: u32,
    pub rest_learned: bool,
    pub total_mw: Option<u32>,
    pub total_measured: bool,
    pub dc_in_mw: Option<u32>,
    /// Positive into battery, negative out of battery (milliwatts).
    pub flow_mw: i32,
}

impl Default for BatteryPopoverState {
    fn default() -> Self {
        Self {
            locale: UiLocale::default(),
            sample_ready: false,
            present: true,
            on_ac: false,
            charging: false,
            discharging: false,
            percent: None,
            seconds_left: None,
            capacity_mwh: None,
            full_mwh: None,
            design_mwh: None,
            cycles: None,
            cpu_mw: None,
            gpu_mw: None,
            gpu_asleep: false,
            rest_mw: 14_000,
            rest_learned: false,
            total_mw: None,
            total_measured: false,
            dc_in_mw: None,
            flow_mw: 0,
        }
    }
}

/// Formats milliwatts into compact human-readable watts (`"42 W"` when `>= 10 W`, else `"4.6 W"`).
pub fn format_watts_mw(mw: u32) -> String {
    let w = f64::from(mw) / 1000.0;
    if w >= 10.0 || mw == 0 {
        format!("{:.0} W", w.round())
    } else {
        format!("{w:.1} W")
    }
}

/// Formats a remaining/until-full duration in seconds.
pub fn format_duration_localized(secs: u32, is_zh: bool) -> String {
    let mins = (secs + 30) / 60;
    if mins == 0 {
        return if is_zh {
            "不足 1 分钟".to_string()
        } else {
            "< 1m".to_string()
        };
    }
    let h = mins / 60;
    let m = mins % 60;
    if is_zh {
        if h > 0 && m > 0 {
            format!("{h} 小时 {m} 分钟")
        } else if h > 0 {
            format!("{h} 小时")
        } else {
            format!("{m} 分钟")
        }
    } else if h > 0 && m > 0 {
        format!("{h}h {m}m")
    } else if h > 0 {
        format!("{h}h")
    } else {
        format!("{m}m")
    }
}

/// Computes battery capacity wear percentage (`1..=99`) when `full_mwh < design_mwh`.
pub fn battery_wear_percent(full_mwh: u32, design_mwh: u32) -> Option<u8> {
    if design_mwh == 0 || full_mwh >= design_mwh {
        return None;
    }
    let pct = (100.0 * f64::from(design_mwh - full_mwh) / f64::from(design_mwh))
        .round()
        .clamp(1.0, 99.0) as u8;
    Some(pct)
}

/// Exact logical popover height (DIPs) matching [`battery_popover_body`] vertical layout.
pub fn compute_battery_popover_height_dip(b: &BatteryPopoverState) -> f32 {
    if !b.sample_ready {
        return 134.0;
    }
    let has_health = b.present && (b.capacity_mwh.is_some() || b.full_mwh.is_some());
    if has_health {
        BATTERY_POPOVER_HEIGHT_DIP
    } else {
        BATTERY_POPOVER_HEIGHT_DIP - 20.0
    }
}

enum BadgeTone {
    Green,
    Amber,
    Neutral,
}

fn status_badge_spec(b: &BatteryPopoverState, s: &I18nStrings) -> (&'static str, BadgeTone) {
    let pct = b.percent.unwrap_or(100);
    if !b.present && b.sample_ready {
        (s.battery_status_none, BadgeTone::Neutral)
    } else if b.charging {
        (s.battery_status_charging, BadgeTone::Green)
    } else if b.on_ac {
        (s.battery_status_plugged, BadgeTone::Green)
    } else if pct <= 20 {
        (s.battery_status_low, BadgeTone::Amber)
    } else {
        (s.battery_status_on_battery, BadgeTone::Neutral)
    }
}

fn subtitle_text(b: &BatteryPopoverState, s: &I18nStrings, is_zh: bool) -> String {
    if !b.present && b.sample_ready {
        return s.battery_no_battery_detected.to_string();
    }
    let pct = b.percent.unwrap_or(0);
    if let Some(secs) = b.seconds_left
        && secs > 0
        && (b.charging || b.discharging)
    {
        let dur = format_duration_localized(secs, is_zh);
        let suffix = if b.charging {
            s.battery_time_until_full_suffix
        } else {
            s.battery_time_remaining_suffix
        };
        return if is_zh {
            format!("{dur}{suffix}")
        } else {
            format!("{dur} {suffix}")
        };
    }
    if b.charging {
        s.battery_charging_ellipsis.to_string()
    } else if b.on_ac {
        if pct >= 99 {
            s.battery_fully_charged.to_string()
        } else {
            s.battery_holding_charge.to_string()
        }
    } else {
        s.battery_estimating.to_string()
    }
}

fn render_header(
    b: &BatteryPopoverState,
    s: &I18nStrings,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let (badge_label, tone) = status_badge_spec(b, s);
    let (pill_bg, pill_border, pill_fg) = match tone {
        BadgeTone::Green => (
            cc_telemetry_green().alpha(if reduce_transparency { 0.28 } else { 0.20 }),
            cc_telemetry_green().alpha(0.46),
            if dark {
                cc_telemetry_green()
            } else {
                fg_primary(false)
            },
        ),
        BadgeTone::Amber => (
            warning_amber_for(dark).alpha(if reduce_transparency { 0.28 } else { 0.20 }),
            warning_amber_for(dark).alpha(0.46),
            if dark {
                warning_amber_for(true)
            } else {
                fg_primary(false)
            },
        ),
        BadgeTone::Neutral => (
            popover_card_fill_accessible(dark, reduce_transparency),
            popover_card_border(dark),
            fg_secondary(dark),
        ),
    };

    row()
        .key("battery-header")
        .w_full()
        .h(22.0)
        .center_y()
        .child(
            text(s.battery_title)
                .key("battery-header-title")
                .font(TextStyle::new(13.5, 650.0))
                .color(fg_primary(dark)),
        )
        .child(spacer())
        .child(
            row()
                .key("battery-status-pill")
                .h(20.0)
                .px(9.0)
                .center()
                .radius(10.0)
                .fill(pill_bg)
                .border(0.75, pill_border)
                .child(
                    text(badge_label)
                        .font(TextStyle::new(10.5, 600.0))
                        .color(pill_fg),
                ),
        )
}

fn render_hero_battery_glyph(b: &BatteryPopoverState, dark: bool) -> El {
    let pct = b.percent.unwrap_or(0).min(100);
    let outline = fg_secondary(dark).alpha(0.55);
    let fill_color = if b.charging || b.on_ac {
        cc_telemetry_green()
    } else if pct <= 10 {
        destructive_red_for(dark)
    } else if pct <= 20 {
        warning_amber_for(dark)
    } else {
        fg_primary(dark).alpha(0.88)
    };
    let fill_w = if !b.present || pct == 0 {
        0.0
    } else {
        (40.0 * (f32::from(pct) / 100.0)).clamp(4.0, 40.0)
    };

    let mut shell = el()
        .key("battery-hero-glyph")
        .size(46.0, 22.0)
        .radius(5.5)
        .continuous_corners()
        .border(1.25, outline)
        .padding(2.0)
        .center_y();
    if fill_w > 0.0 {
        shell = shell.child(
            el().size(fill_w, 16.0)
                .radius(3.0)
                .continuous_corners()
                .fill(fill_color),
        );
    }
    if b.charging || b.on_ac {
        shell = shell.child(
            el().size(13.0, 13.0)
                .absolute(16.5, 4.5)
                .center()
                .child(icon(&BATTERY_HERO_BOLT_KNOCKOUT_ICON, 13.0).color(Color::BLACK.alpha(0.55)))
                .child(icon(&BATTERY_HERO_BOLT_ICON, 13.0).color(Color::WHITE).absolute(0.0, 0.0)),
        );
    }

    row()
        .gap(2.0)
        .center_y()
        .child(shell)
        .child(el().size(2.5, 8.5).radius(1.25).fill(outline))
}

fn render_hero_row(b: &BatteryPopoverState, s: &I18nStrings, is_zh: bool, dark: bool) -> El {
    let pct_text = if b.present {
        b.percent.map_or_else(|| "—".to_string(), |p| p.min(100).to_string())
    } else {
        "—".to_string()
    };
    let sub = subtitle_text(b, s, is_zh);

    let mut value_row = row().gap(2.0).items_end().child(
        text(pct_text)
            .key("battery-hero-percent")
            .font(TextStyle::new(30.0, 680.0).features("'tnum' 1"))
            .color(fg_primary(dark)),
    );
    if b.present && b.percent.is_some() {
        value_row = value_row.child(
            el().pb(4.0).child(
                text("%")
                    .font(TextStyle::new(14.0, 560.0))
                    .color(fg_secondary(dark)),
            ),
        );
    }

    row()
        .key("battery-hero")
        .w_full()
        .h(50.0)
        .gap(12.0)
        .center_y()
        .child(render_hero_battery_glyph(b, dark))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(value_row)
                .child(
                    text(sub)
                        .key("battery-hero-subtitle")
                        .truncate()
                        .font(TextStyle::new(11.5, 500.0))
                        .color(fg_secondary(dark)),
                ),
        )
}

fn render_power_tile(
    key: &'static str,
    title: &str,
    value: &str,
    sub: &str,
    value_color: Color,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    col()
        .key(key)
        .grow(1.0)
        .h(BATTERY_POPOVER_TILE_HEIGHT_DIP)
        .py(7.0)
        .px(9.0)
        .gap(2.0)
        .radius(BATTERY_POPOVER_TILE_RADIUS_DIP)
        .continuous_corners()
        .fill(popover_card_fill_accessible(dark, reduce_transparency))
        .border(0.75, popover_card_border(dark))
        .child(
            text(title)
                .truncate()
                .font(TextStyle::new(10.0, 540.0))
                .color(fg_muted(dark)),
        )
        .child(
            text(value)
                .truncate()
                .font(TextStyle::new(14.5, 660.0).features("'tnum' 1"))
                .color(value_color),
        )
        .child(
            text(sub)
                .truncate()
                .font(TextStyle::new(9.5, 500.0))
                .color(fg_disabled(dark)),
        )
}

fn render_power_tiles(
    b: &BatteryPopoverState,
    s: &I18nStrings,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let primary = fg_primary(dark);
    let green = if dark {
        cc_telemetry_green()
    } else {
        fg_primary(false)
    };

    let (dc_val, dc_sub) = if b.on_ac || !b.present {
        let val = b.dc_in_mw.map_or_else(|| "—".to_string(), |w| format!("≈{}", format_watts_mw(w)));
        (val, s.battery_sub_adapter)
    } else {
        ("0 W".to_string(), s.battery_sub_unplugged)
    };

    let total_val = b.total_mw.map_or_else(
        || "—".to_string(),
        |w| {
            let formatted = format_watts_mw(w);
            if b.total_measured {
                formatted
            } else {
                format!("≈{formatted}")
            }
        },
    );
    let total_sub = if b.total_measured {
        s.battery_sub_measured
    } else {
        s.battery_sub_estimated
    };

    let (flow_title, flow_val, flow_sub, flow_color) = if !b.present {
        (s.battery_tile_from_battery, "—".to_string(), s.battery_sub_idle, primary)
    } else if b.flow_mw > 200 {
        (
            s.battery_tile_into_battery,
            format_watts_mw(b.flow_mw.unsigned_abs()),
            s.battery_sub_charging,
            green,
        )
    } else if b.flow_mw < -200 {
        (
            s.battery_tile_from_battery,
            format_watts_mw(b.flow_mw.unsigned_abs()),
            s.battery_sub_discharging,
            primary,
        )
    } else {
        (s.battery_tile_from_battery, "0 W".to_string(), s.battery_sub_idle, primary)
    };

    row()
        .key("battery-power-tiles")
        .w_full()
        .gap(BATTERY_POPOVER_TILE_GAP_DIP)
        .child(render_power_tile(
            "battery-tile-dc-in",
            s.battery_tile_dc_in,
            &dc_val,
            dc_sub,
            primary,
            dark,
            reduce_transparency,
        ))
        .child(render_power_tile(
            "battery-tile-total",
            s.battery_tile_total_draw,
            &total_val,
            total_sub,
            primary,
            dark,
            reduce_transparency,
        ))
        .child(render_power_tile(
            "battery-tile-flow",
            flow_title,
            &flow_val,
            flow_sub,
            flow_color,
            dark,
            reduce_transparency,
        ))
}

fn render_breakdown(
    b: &BatteryPopoverState,
    s: &I18nStrings,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let cpu = b.cpu_mw.unwrap_or(0);
    let gpu = b.gpu_mw.unwrap_or(0);
    let rest = b.rest_mw;
    let total = (cpu + gpu + rest).max(1);

    let cpu_color = accent_blue_for(dark);
    let gpu_color = cc_telemetry_green();
    let rest_color = if dark {
        Color::WHITE.alpha(0.30)
    } else {
        Color::BLACK.alpha(0.24)
    };

    let active_segs = [cpu > 0, gpu > 0, rest > 0].into_iter().filter(|&x| x).count();
    let inner_w = (BATTERY_POPOVER_WIDTH_DIP - BATTERY_POPOVER_PAD_DIP * 2.0)
        - (active_segs.saturating_sub(1) as f32) * 1.5;

    let mut bar = row()
        .key("battery-breakdown-bar")
        .w_full()
        .h(BATTERY_POPOVER_BAR_HEIGHT_DIP)
        .radius(3.0)
        .clip_rounded(3.0)
        .gap(1.5)
        .fill(popover_card_fill_accessible(dark, reduce_transparency));

    for (seg_mw, color) in [(cpu, cpu_color), (gpu, gpu_color), (rest, rest_color)] {
        if seg_mw > 0 {
            let w = (inner_w * (seg_mw as f32 / total as f32)).max(3.0);
            bar = bar.child(el().w(w).h_full().fill(color));
        }
    }

    let legend_dot = |c: Color| el().size(6.0, 6.0).radius(3.0).fill(c);
    let legend_item = |dot_color: Color, txt: String| {
        row()
            .gap(4.0)
            .center_y()
            .child(legend_dot(dot_color))
            .child(
                text(txt)
                    .font(TextStyle::new(10.0, 520.0).features("'tnum' 1"))
                    .color(fg_secondary(dark)),
            )
    };

    let cpu_txt = b
        .cpu_mw
        .map_or_else(|| format!("{} —", s.battery_legend_cpu), |w| {
            format!("{} {}", s.battery_legend_cpu, format_watts_mw(w))
        });
    let gpu_txt = if b.gpu_asleep {
        s.battery_legend_gpu_off.to_string()
    } else {
        b.gpu_mw.map_or_else(
            || format!("{} —", s.battery_legend_gpu),
            |w| format!("{} {}", s.battery_legend_gpu, format_watts_mw(w)),
        )
    };
    let rest_txt = format!(
        "{} {}{}",
        s.battery_legend_rest,
        if b.rest_learned { "" } else { "~" },
        format_watts_mw(b.rest_mw)
    );

    col()
        .key("battery-breakdown")
        .w_full()
        .gap(5.0)
        .child(bar)
        .child(
            row()
                .key("battery-breakdown-legend")
                .w_full()
                .h(15.0)
                .gap(10.0)
                .center_y()
                .child(legend_item(cpu_color, cpu_txt))
                .child(legend_item(gpu_color, gpu_txt))
                .child(legend_item(rest_color, rest_txt)),
        )
}

fn render_footer(b: &BatteryPopoverState, s: &I18nStrings, dark: bool) -> El {
    let mut footer = col().key("battery-footer").w_full().gap(4.0);

    if b.present
        && let Some(full) = b.full_mwh
    {
        let cur = b.capacity_mwh.unwrap_or(0);
        let mut parts = vec![format!(
            "{:.1} / {:.1} Wh",
            f64::from(cur) / 1000.0,
            f64::from(full) / 1000.0
        )];
        if let Some(wear) = b.design_mwh.and_then(|d| battery_wear_percent(full, d)) {
            parts.push(format!("{wear}% {}", s.battery_wear_suffix));
        }
        if let Some(cyc) = b.cycles {
            parts.push(format!("{cyc} {}", s.battery_cycles_suffix));
        }
        footer = footer.child(
            text(parts.join(" · "))
                .key("battery-health-line")
                .h(16.0)
                .truncate()
                .font(TextStyle::new(10.5, 520.0).features("'tnum' 1"))
                .color(fg_secondary(dark)),
        );
    }

    let note = if b.total_measured {
        s.battery_note_measured
    } else if b.rest_learned {
        s.battery_note_learned
    } else {
        s.battery_note_uncalibrated
    };
    footer.child(
        text(note)
            .key("battery-calibration-note")
            .w_full()
            .h(30.0)
            .font(TextStyle::new(10.0, 480.0))
            .color(fg_muted(dark)),
    )
}

/// Builds the full declarative Rune tree for [`PopoverContent::Battery`].
pub(super) fn battery_popover_body(
    b: &BatteryPopoverState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let s = b.locale.strings();
    let is_zh = b.locale == UiLocale::ZhCn;

    let mut root = col()
        .key("popover-battery")
        .w_full()
        .h_full()
        .padding(BATTERY_POPOVER_PAD_DIP)
        .gap(8.0)
        .child(render_header(b, s, dark, reduce_transparency))
        .child(render_hero_row(b, s, is_zh, dark));

    if !b.sample_ready {
        root = root.child(
            text(s.battery_reading_sensors)
                .key("battery-reading-sensors")
                .h(20.0)
                .font(TextStyle::new(11.0, 500.0))
                .color(fg_muted(dark)),
        );
    } else {
        root = root
            .child(render_power_tiles(b, s, dark, reduce_transparency))
            .child(render_breakdown(b, s, dark, reduce_transparency))
            .child(el().w_full().h(1.0).fill(popover_separator(dark)))
            .child(render_footer(b, s, dark));
    }

    root
}
