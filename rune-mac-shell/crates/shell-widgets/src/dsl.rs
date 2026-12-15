use rune_script::runtime::{Object, Value, VmResult};
use rune_script::{ContextError, Module, ToValue};

/// Registers ergonomics-first declarative `::ui::*` builder helpers (`<= 5` args per Rune 0.14
/// `Function` limit) returning plain Object trees validated by `ir_decode`.
pub fn install_ui_dsl_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate("ui")?;
    register_containers(&mut m)?;
    register_leaves(&mut m)?;
    register_visuals(&mut m)?;
    ctx.install(m)
}

fn register_containers(m: &mut Module) -> Result<(), ContextError> {
    m.function("tree", |bg: Object, next_refresh_secs: i64, relevance: f64, root: Object| -> VmResult<Object> {
        let mut obj = Object::new();
        put_val(&mut obj, "background", bg.to_value().unwrap());
        put_val(&mut obj, "next_refresh_secs", next_refresh_secs.to_value().unwrap());
        put_val(&mut obj, "relevance", relevance.to_value().unwrap());
        put_val(&mut obj, "root", root.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("tree_loading", |bg: Object, next_refresh_secs: i64, relevance: f64, root: Object| -> VmResult<Object> {
        let mut obj = Object::new();
        put_val(&mut obj, "background", bg.to_value().unwrap());
        put_val(&mut obj, "next_refresh_secs", next_refresh_secs.to_value().unwrap());
        put_val(&mut obj, "relevance", relevance.to_value().unwrap());
        put_val(&mut obj, "skeleton", true.to_value().unwrap());
        put_val(&mut obj, "root", root.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("gradient", |from_rgb: Vec<i64>, to_rgb: Vec<i64>, angle_deg: f64| -> VmResult<Object> {
        let mut obj = Object::new();
        put_str(&mut obj, "kind", "gradient");
        put_val(&mut obj, "from", from_rgb.to_value().unwrap());
        put_val(&mut obj, "to", to_rgb.to_value().unwrap());
        put_val(&mut obj, "angle", angle_deg.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("solid_bg", |rgb: Vec<i64>| -> VmResult<Object> {
        let mut obj = Object::new();
        put_str(&mut obj, "kind", "solid");
        put_val(&mut obj, "rgb", rgb.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("glass_bg", || -> VmResult<Object> {
        let mut obj = Object::new();
        put_str(&mut obj, "kind", "glass");
        VmResult::Ok(obj)
    }).build()?;

    m.function("photo_bg", |theme_id: &str, scrim_alpha: f64| -> VmResult<Object> {
        let mut obj = Object::new();
        put_str(&mut obj, "kind", "photo");
        put_str(&mut obj, "theme_id", theme_id);
        put_val(&mut obj, "scrim_alpha", scrim_alpha.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function(
        "local_photo_bg",
        |path: &str, fallback_theme_id: &str, scrim_alpha: f64| -> VmResult<Object> {
            let mut obj = Object::new();
            put_str(&mut obj, "kind", "local_photo");
            put_str(&mut obj, "path", path);
            put_str(&mut obj, "fallback_theme_id", fallback_theme_id);
            put_val(&mut obj, "scrim_alpha", scrim_alpha.to_value().unwrap());
            VmResult::Ok(obj)
        },
    )
    .build()?;

    m.function("col", |key: &str, gap: f64, pad: f64, align: &str, children: Vec<Value>| -> VmResult<Object> {
        let mut obj = base_node("column", key);
        put_val(&mut obj, "gap", gap.to_value().unwrap());
        put_val(&mut obj, "pad", pad.to_value().unwrap());
        put_str(&mut obj, "align", align);
        put_val(&mut obj, "children", children.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("row", |key: &str, gap: f64, pad: f64, align: &str, children: Vec<Value>| -> VmResult<Object> {
        let mut obj = base_node("row", key);
        put_val(&mut obj, "gap", gap.to_value().unwrap());
        put_val(&mut obj, "pad", pad.to_value().unwrap());
        put_str(&mut obj, "align", align);
        put_val(&mut obj, "children", children.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("zstack", |key: &str, children: Vec<Value>| -> VmResult<Object> {
        let mut obj = base_node("zstack", key);
        put_val(&mut obj, "children", children.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("section", |key: &str, radius: f64, pad: f64, role: &str, child: Value| -> VmResult<Object> {
        let mut obj = base_node("section", key);
        put_val(&mut obj, "radius", radius.to_value().unwrap());
        put_val(&mut obj, "pad", pad.to_value().unwrap());
        put_str(&mut obj, "role", role);
        put_val(&mut obj, "child", child);
        VmResult::Ok(obj)
    }).build()?;

    m.function("spacer", |key: &str, min_dip: f64| -> VmResult<Object> {
        let mut obj = base_node("spacer", key);
        put_val(&mut obj, "min", min_dip.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    Ok(())
}

fn register_leaves(m: &mut Module) -> Result<(), ContextError> {
    m.function("text", |key: &str, value: &str, font: &str, size: f64, style_or_role: Value| -> VmResult<Object> {
        let mut obj = base_node("text", key);
        put_str(&mut obj, "value", value);
        put_str(&mut obj, "font", font);
        put_val(&mut obj, "size", size.to_value().unwrap());
        if let Ok(role) = rune_script::from_value::<String>(style_or_role.clone()) {
            put_str(&mut obj, "role", &role);
        } else if let Ok(opts) = rune_script::from_value::<Object>(style_or_role) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("icon", |key: &str, symbol: &str, size: f64, role: &str| -> VmResult<Object> {
        let mut obj = base_node("icon", key);
        put_str(&mut obj, "symbol", symbol);
        put_val(&mut obj, "size", size.to_value().unwrap());
        put_str(&mut obj, "role", role);
        VmResult::Ok(obj)
    }).build()?;

    m.function("image", |key: &str, source: &str, width: f64, height: f64, extra: Value| -> VmResult<Object> {
        let mut obj = base_node("image", key);
        put_str(&mut obj, "source", source);
        put_val(&mut obj, "w", width.to_value().unwrap());
        put_val(&mut obj, "h", height.to_value().unwrap());
        if let Ok(sym) = rune_script::from_value::<String>(extra.clone()) {
            put_str(&mut obj, "fallback", &sym);
        } else if let Ok(opts) = rune_script::from_value::<Object>(extra) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("button", |key: &str, label: &str, slot_id: &str, role: &str, extra: Value| -> VmResult<Object> {
        let mut obj = base_node("button", key);
        put_str(&mut obj, "label", label);
        put_str(&mut obj, "slot_id", slot_id);
        put_str(&mut obj, "role", role);
        put_val(&mut obj, "pill", true.to_value().unwrap());
        put_val(&mut obj, "min_w", 28.0_f64.to_value().unwrap());
        put_val(&mut obj, "min_h", 28.0_f64.to_value().unwrap());
        if let Ok(sym) = rune_script::from_value::<String>(extra.clone()) {
            put_str(&mut obj, "symbol", &sym);
        } else if let Ok(opts) = rune_script::from_value::<Object>(extra) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("toggle", |key: &str, label: &str, checked: bool, slot_id: &str| -> VmResult<Object> {
        let mut obj = base_node("toggle", key);
        put_str(&mut obj, "label", label);
        put_val(&mut obj, "checked", checked.to_value().unwrap());
        put_str(&mut obj, "slot_id", slot_id);
        VmResult::Ok(obj)
    }).build()?;

    m.function("notepad", |key: &str, text: &str, placeholder: &str, slot_id: &str, extra: Value| -> VmResult<Object> {
        let mut obj = base_node("notepad", key);
        put_str(&mut obj, "text", text);
        put_str(&mut obj, "placeholder", placeholder);
        put_str(&mut obj, "slot_id", slot_id);
        put_val(&mut obj, "font_size", 12.5_f64.to_value().unwrap());
        put_val(&mut obj, "min_h", 72.0_f64.to_value().unwrap());
        put_str(&mut obj, "role", "primary");
        put_str(&mut obj, "title", "");
        put_val(&mut obj, "compact", false.to_value().unwrap());
        put_val(&mut obj, "show_copy", false.to_value().unwrap());
        put_val(&mut obj, "show_clear", false.to_value().unwrap());
        put_val(&mut obj, "copied", false.to_value().unwrap());
        if let Ok(opts) = rune_script::from_value::<Object>(extra) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("badge", |key: &str, text: &str, symbol: Option<String>, role: &str| -> VmResult<Object> {
        let mut obj = base_node("badge", key);
        put_str(&mut obj, "text", text);
        if let Some(sym) = symbol {
            put_str(&mut obj, "symbol", &sym);
        }
        put_str(&mut obj, "role", role);
        VmResult::Ok(obj)
    }).build()?;

    m.function("divider", |key: &str| -> VmResult<Object> {
        VmResult::Ok(base_node("divider", key))
    }).build()?;

    m.function("skeleton", |key: &str, width: Option<f64>, height: f64, radius: f64| -> VmResult<Object> {
        let mut obj = base_node("skeleton", key);
        if let Some(w) = width {
            put_val(&mut obj, "width", w.to_value().unwrap());
        }
        put_val(&mut obj, "height", height.to_value().unwrap());
        put_val(&mut obj, "radius", radius.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    Ok(())
}

fn register_visuals(m: &mut Module) -> Result<(), ContextError> {
    m.function("ring", |key: &str, value_01: f64, diameter: f64, role: &str, extra: Value| -> VmResult<Object> {
        let mut obj = base_node("ring", key);
        put_val(&mut obj, "value", value_01.to_value().unwrap());
        put_val(&mut obj, "diameter", diameter.to_value().unwrap());
        put_str(&mut obj, "role", role);
        if let Ok(sym) = rune_script::from_value::<String>(extra.clone()) {
            put_str(&mut obj, "center_icon", &sym);
        } else if let Ok(opts) = rune_script::from_value::<Object>(extra) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("gauge", |key: &str, value_01: f64, height: f64, role: &str| -> VmResult<Object> {
        let mut obj = base_node("gauge", key);
        put_val(&mut obj, "value", value_01.to_value().unwrap());
        put_val(&mut obj, "height", height.to_value().unwrap());
        put_str(&mut obj, "role", role);
        VmResult::Ok(obj)
    }).build()?;

    m.function("sparkline", |key: &str, points: Vec<f64>, height: f64, role: &str, show_area: bool| -> VmResult<Object> {
        let mut obj = base_node("sparkline", key);
        put_val(&mut obj, "points", points.to_value().unwrap());
        put_val(&mut obj, "height", height.to_value().unwrap());
        put_str(&mut obj, "role", role);
        put_val(&mut obj, "show_area", show_area.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("bars", |key: &str, values: Vec<f64>, labels: Vec<String>, height: f64, role: &str| -> VmResult<Object> {
        let mut obj = base_node("bars", key);
        put_val(&mut obj, "values", values.to_value().unwrap());
        put_val(&mut obj, "labels", labels.to_value().unwrap());
        put_val(&mut obj, "height", height.to_value().unwrap());
        put_str(&mut obj, "role", role);
        VmResult::Ok(obj)
    }).build()?;

    m.function("clock", |key: &str, hour: i64, minute: i64, second: i64, diam_or_opts: Value| -> VmResult<Object> {
        let mut obj = base_node("clock", key);
        put_val(&mut obj, "hour", hour.to_value().unwrap());
        put_val(&mut obj, "minute", minute.to_value().unwrap());
        put_val(&mut obj, "second", second.to_value().unwrap());
        put_val(&mut obj, "show_seconds", true.to_value().unwrap());
        put_val(&mut obj, "sweep_seconds", true.to_value().unwrap());
        put_val(&mut obj, "live", true.to_value().unwrap());
        if let Ok(diam) = rune_script::from_value::<f64>(diam_or_opts.clone()) {
            put_val(&mut obj, "diameter", diam.to_value().unwrap());
        } else if let Ok(diam_i) = rune_script::from_value::<i64>(diam_or_opts.clone()) {
            put_val(&mut obj, "diameter", (diam_i as f64).to_value().unwrap());
        } else if let Ok(opts) = rune_script::from_value::<Object>(diam_or_opts) {
            for (k, v) in opts {
                put_val(&mut obj, k.as_str(), v);
            }
        }
        VmResult::Ok(obj)
    }).build()?;

    m.function("calendar_grid", |key: &str, year: i64, month: i64, today: i64, compact: bool| -> VmResult<Object> {
        let yr = year.clamp(1970, 2100) as i32;
        let mo = month.clamp(1, 12) as u8;
        let dim = days_in_month_gregorian(yr, mo);
        let first_wd = weekday_sun0_gregorian(yr, mo, 1);
        let mut obj = base_node("calendar_grid", key);
        put_val(&mut obj, "year", i64::from(yr).to_value().unwrap());
        put_val(&mut obj, "month", i64::from(mo).to_value().unwrap());
        put_val(&mut obj, "today", today.clamp(0, i64::from(dim)).to_value().unwrap());
        put_val(&mut obj, "first_weekday", i64::from(first_wd).to_value().unwrap());
        put_val(&mut obj, "days_in_month", i64::from(dim).to_value().unwrap());
        put_val(&mut obj, "compact", compact.to_value().unwrap());
        VmResult::Ok(obj)
    }).build()?;

    m.function("temp_bar", |key: &str, low_01: f64, high_01: f64, current_01: f64| -> VmResult<Object> {
        let mut obj = base_node("temp_bar", key);
        put_val(&mut obj, "low_01", low_01.to_value().unwrap());
        put_val(&mut obj, "high_01", high_01.to_value().unwrap());
        if (0.0..=1.0).contains(&current_01) {
            put_val(&mut obj, "current_01", current_01.to_value().unwrap());
        }
        VmResult::Ok(obj)
    }).build()?;

    Ok(())
}

fn days_in_month_gregorian(year: i32, month: u8) -> u8 {
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

fn weekday_sun0_gregorian(year: i32, month: u8, day: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year;
    let m = usize::from(month.clamp(1, 12));
    if m < 3 {
        y -= 1;
    }
    ((y + y / 4 - y / 100 + y / 400 + T[m - 1] + i32::from(day)).rem_euclid(7)) as u8
}

fn base_node(kind: &str, key: &str) -> Object {
    let mut obj = Object::new();
    put_str(&mut obj, "kind", kind);
    put_str(&mut obj, "key", key);
    obj
}

fn put_str(obj: &mut Object, k: &str, v: &str) {
    if let Ok(key) = rune_script::alloc::String::try_from(k)
        && let Ok(val) = v.to_value()
    {
        let _ = obj.insert(key, val);
    }
}

fn put_val(obj: &mut Object, k: &str, v: Value) {
    if let Ok(key) = rune_script::alloc::String::try_from(k) {
        let _ = obj.insert(key, v);
    }
}
