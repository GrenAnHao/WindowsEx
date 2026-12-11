use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module, ToValue};

use crate::host::context::{HostExecSlot, current_exec_ctx};

/// Native Rust `FloatSeries` statistical helpers keeping heavy loop compute out of Rune VM.
pub fn compute_ema(values: &[f64], period: usize) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let p = period.max(1) as f64;
    let alpha = 2.0 / (p + 1.0);
    let mut out = Vec::with_capacity(values.len());
    let mut current = values[0];
    out.push(current);
    for &v in &values[1..] {
        current = alpha * v + (1.0 - alpha) * current;
        out.push(current);
    }
    out
}

/// Largest-Triangle-Three-Buckets downsampling preserving visual extrema of sparklines.
pub fn compute_lttb(values: &[f64], target_points: usize) -> Vec<f64> {
    if values.len() <= target_points || target_points < 3 {
        return values.to_vec();
    }
    let mut out = Vec::with_capacity(target_points);
    out.push(values[0]);
    let every = (values.len() - 2) as f64 / (target_points - 2) as f64;
    let mut a_idx = 0usize;

    for i in 0..(target_points - 2) {
        let range_start = ((i as f64 + 1.0) * every).floor() as usize + 1;
        let range_end = (((i as f64 + 2.0) * every).floor() as usize + 1).min(values.len());
        let avg_slice = &values[range_start..range_end];
        let (avg_x, avg_y) = if avg_slice.is_empty() {
            (range_start as f64, values[range_start.min(values.len() - 1)])
        } else {
            let sum_x: f64 = (range_start..range_end).map(|x| x as f64).sum();
            let sum_y: f64 = avg_slice.iter().sum();
            let len = avg_slice.len() as f64;
            (sum_x / len, sum_y / len)
        };

        let bucket_start = ((i as f64) * every).floor() as usize + 1;
        let bucket_end = (((i as f64 + 1.0) * every).floor() as usize + 1).min(values.len() - 1);
        let ax = a_idx as f64;
        let ay = values[a_idx];
        let mut best_area = -1.0_f64;
        let mut best_idx = bucket_start;
        for (offset, &val) in values[bucket_start..bucket_end].iter().enumerate() {
            let px = (bucket_start + offset) as f64;
            let area = ((ax - avg_x) * (val - ay) - (ax - px) * (avg_y - ay)).abs() * 0.5;
            if area > best_area {
                best_area = area;
                best_idx = bucket_start + offset;
            }
        }
        out.push(values[best_idx]);
        a_idx = best_idx;
    }

    out.push(*values.last().unwrap());
    out
}

/// Installs `::host::compute` (`ema`, `lttb`, `min_max`, `pct_change`) gated on `"compute"`.
pub fn install_compute_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["compute"])?;

    let c_ema = exec_slot.clone();
    m.function("ema", move |values: Vec<f64>, period: i64| -> VmResult<Vec<f64>> {
        if let Some(host) = current_exec_ctx(&c_ema)
            && let Err(err) = host.require_permission("compute")
        {
            return VmResult::Err(VmError::panic(err));
        }
        VmResult::Ok(compute_ema(&values, period.max(1) as usize))
    })
    .build()?;

    let c_lttb = exec_slot.clone();
    m.function("lttb", move |values: Vec<f64>, target: i64| -> VmResult<Vec<f64>> {
        if let Some(host) = current_exec_ctx(&c_lttb)
            && let Err(err) = host.require_permission("compute")
        {
            return VmResult::Err(VmError::panic(err));
        }
        VmResult::Ok(compute_lttb(&values, target.max(2) as usize))
    })
    .build()?;

    let c_mm = exec_slot.clone();
    m.function("min_max", move |values: Vec<f64>| -> VmResult<Object> {
        if let Some(host) = current_exec_ctx(&c_mm)
            && let Err(err) = host.require_permission("compute")
        {
            return VmResult::Err(VmError::panic(err));
        }
        let mut obj = Object::new();
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let (min_v, max_v) = if values.is_empty() { (0.0, 0.0) } else { (min, max) };
        let _ = obj.insert("min".try_into().unwrap(), min_v.to_value().unwrap());
        let _ = obj.insert("max".try_into().unwrap(), max_v.to_value().unwrap());
        VmResult::Ok(obj)
    })
    .build()?;

    m.function("pct_change", move |values: Vec<f64>| -> VmResult<f64> {
        if let Some(host) = current_exec_ctx(&exec_slot)
            && let Err(err) = host.require_permission("compute")
        {
            return VmResult::Err(VmError::panic(err));
        }
        if values.len() < 2 || values[0].abs() <= f64::EPSILON {
            return VmResult::Ok(0.0);
        }
        let last = *values.last().unwrap();
        VmResult::Ok(((last - values[0]) / values[0]) * 100.0)
    })
    .build()?;

    ctx.install(m)
}
