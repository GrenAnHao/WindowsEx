use rune_script::Value;
use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};

use crate::host::context::{to_vm_result, val_of, with_exec_ctx};

#[inline]
fn parse_cfg<R>(key: &str, default: R, parse: impl FnOnce(&str) -> Option<R>) -> R {
    with_exec_ctx(|h| {
        if h.settings.is_empty() { return None; }
        h.settings.get(key).and_then(|v| parse(v.as_str()))
    }).flatten().unwrap_or(default)
}

/// Installs `::host::config` exposing per-instance persistent settings (`get`, `get_bool`,
/// `get_int`, `get_float`) set by the user in the widget's independent settings sheet.
pub fn install_config_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["config"])?;
    m.function("get", |key: &str, default: Value| -> VmResult<Value> {
        let found = with_exec_ctx(|h| {
            if h.settings.is_empty() { return None; }
            h.settings.get(key).filter(|v| !v.is_empty()).map(|v| val_of(v.as_str()))
        }).flatten();
        match found {
            Some(res) => to_vm_result(res),
            None => VmResult::Ok(default),
        }
    }).build()?;
    m.function("get_bool", |key: &str, default: bool| -> VmResult<bool> {
        VmResult::Ok(parse_cfg(key, default, |v| match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        }))
    }).build()?;
    m.function("get_int", |key: &str, default: i64| -> VmResult<i64> {
        VmResult::Ok(parse_cfg(key, default, |v| v.trim().parse::<i64>().ok()))
    }).build()?;
    m.function("get_float", |key: &str, default: f64| -> VmResult<f64> {
        VmResult::Ok(parse_cfg(key, default, |v| v.trim().parse::<f64>().ok().filter(|n| n.is_finite())))
    }).build()?;
    ctx.install(m)
}
