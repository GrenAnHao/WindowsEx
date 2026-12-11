use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};

use crate::host::context::{HostExecSlot, current_exec_ctx};

/// Installs `::host::config` exposing per-instance persistent settings (`get`, `get_bool`,
/// `get_int`) set by the user in the widget's independent settings sheet.
pub fn install_config_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["config"])?;

    let s_str = exec_slot.clone();
    m.function("get", move |key: &str, default: &str| -> VmResult<String> {
        let val = current_exec_ctx(&s_str)
            .and_then(|host| host.settings.get(key).cloned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| default.to_string());
        VmResult::Ok(val)
    })
    .build()?;

    let s_bool = exec_slot.clone();
    m.function("get_bool", move |key: &str, default: bool| -> VmResult<bool> {
        let parsed = current_exec_ctx(&s_bool)
            .and_then(|host| host.settings.get(key).cloned())
            .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => Some(true),
                "0" | "false" | "no" | "off" => Some(false),
                _ => None,
            })
            .unwrap_or(default);
        VmResult::Ok(parsed)
    })
    .build()?;

    m.function("get_int", move |key: &str, default: i64| -> VmResult<i64> {
        let parsed = current_exec_ctx(&exec_slot)
            .and_then(|host| host.settings.get(key).cloned())
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(default);
        VmResult::Ok(parsed)
    })
    .build()?;

    ctx.install(m)
}
