use rune_script::Value;
use rune_script::runtime::{Vec as RuneVec, VmError, VmResult};
use rune_script::{ContextError, Module};

use crate::host::context::{to_vm_result, val_of, vec_push_val, with_exec_ctx};

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct MinMax {
    #[rune(get)]
    min: f64,
    #[rune(get)]
    max: f64,
}

#[inline]
fn val_to_f64(v: &Value) -> Option<f64> {
    v.as_float().ok().or_else(|| v.as_integer::<i64>().ok().map(|n| n as f64))
}

/// Native Rust `FloatSeries` statistical helpers keeping heavy loop compute out of Rune VM.
pub fn compute_ema(values: &[f64], period: usize) -> Vec<f64> {
    if values.is_empty() { return Vec::new(); }
    let alpha = 2.0 / (period.max(1) as f64 + 1.0);
    let mut cur = if values[0].is_finite() { values[0] } else { 0.0 };
    let mut out = Vec::with_capacity(values.len());
    out.push(cur);
    for &v in &values[1..] {
        if v.is_finite() { cur = alpha * v + (1.0 - alpha) * cur; }
        out.push(cur);
    }
    out
}

/// Largest-Triangle-Three-Buckets downsampling preserving visual extrema of sparklines.
pub fn compute_lttb(values: &[f64], target_points: usize) -> Vec<f64> {
    if values.len() <= target_points || target_points < 2 { return values.to_vec(); }
    if target_points == 2 { return vec![values[0], values[values.len() - 1]]; }
    let mut out = Vec::with_capacity(target_points);
    out.push(values[0]);
    let every = (values.len() - 2) as f64 / (target_points - 2) as f64;
    let mut a_idx = 0usize;
    for i in 0..(target_points - 2) {
        let rs = ((i as f64 + 1.0) * every).floor() as usize + 1;
        let re = (((i as f64 + 2.0) * every).floor() as usize + 1).min(values.len());
        let avg = &values[rs..re];
        let (avg_x, avg_y) = if avg.is_empty() {
            (rs as f64, values[rs.min(values.len() - 1)])
        } else {
            ((rs..re).map(|x| x as f64).sum::<f64>() / avg.len() as f64, avg.iter().sum::<f64>() / avg.len() as f64)
        };
        let bs = ((i as f64) * every).floor() as usize + 1;
        let be = (((i as f64 + 1.0) * every).floor() as usize + 1).min(values.len() - 1);
        let (ax, ay, mut best_area, mut best_idx) = (a_idx as f64, values[a_idx], -1.0_f64, bs);
        for (off, &val) in values[bs..be].iter().enumerate() {
            let area = ((ax - avg_x) * (val - ay) - (ax - (bs + off) as f64) * (avg_y - ay)).abs() * 0.5;
            if area > best_area { best_area = area; best_idx = bs + off; }
        }
        out.push(values[best_idx]);
        a_idx = best_idx;
    }
    out.push(values[values.len() - 1]);
    out
}

fn check_compute_perm() -> Result<(), VmError> {
    if let Some(Err(err)) = with_exec_ctx(|h| h.require_permission("compute")) { return Err(VmError::panic(err)); }
    Ok(())
}

/// Installs `::host::compute` (`ema`, `lttb`, `min_max`, `pct_change`) gated on `"compute"`.
pub fn install_compute_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["compute"])?;
    m.ty::<MinMax>()?;
    m.function("ema", |values: &[Value], period: i64| -> VmResult<RuneVec> {
        to_vm_result((|| -> Result<RuneVec, VmError> {
            check_compute_perm()?;
            let mut out = RuneVec::with_capacity(values.len()).map_err(|_| VmError::panic("alloc limit exceeded"))?;
            if values.is_empty() { return Ok(out); }
            let alpha = 2.0 / (period.max(1) as f64 + 1.0);
            let first = val_to_f64(&values[0]).filter(|v| v.is_finite()).unwrap_or(0.0);
            let mut cur = first;
            vec_push_val(&mut out, cur)?;
            for v in &values[1..] {
                if let Some(x) = val_to_f64(v) && x.is_finite() { cur = alpha * x + (1.0 - alpha) * cur; }
                vec_push_val(&mut out, cur)?;
            }
            Ok(out)
        })())
    }).build()?;
    m.function("lttb", |values: Value, target: i64| -> VmResult<Value> {
        let t_pts = target.max(2) as usize;
        let len_opt = match check_compute_perm() {
            Ok(()) => values.borrow_ref::<RuneVec>().map(|v| v.len()).map_err(|_| VmError::panic("lttb expects an array")),
            Err(e) => Err(e),
        };
        let len = match len_opt { Ok(l) => l, Err(e) => return VmResult::Err(e) };
        if len <= t_pts {
            return VmResult::Ok(values);
        }
        to_vm_result((|| -> Result<Value, VmError> {
            let list = values.borrow_ref::<RuneVec>().map_err(|_| VmError::panic("lttb expects an array"))?;
            let buf: Vec<f64> = list.iter().map(|v| val_to_f64(v).unwrap_or(0.0)).collect();
            drop(list);
            let sampled = compute_lttb(&buf, t_pts);
            let mut out = RuneVec::with_capacity(sampled.len()).map_err(|_| VmError::panic("alloc limit exceeded"))?;
            for v in sampled { vec_push_val(&mut out, v)?; }
            val_of(out)
        })())
    }).build()?;
    m.function("min_max", |values: &[Value]| -> VmResult<MinMax> {
        to_vm_result((|| -> Result<MinMax, VmError> {
            check_compute_perm()?;
            let mut finite = values.iter().filter_map(val_to_f64).filter(|v| v.is_finite());
            let (min, max) = finite.next().map_or((0.0, 0.0), |f| finite.fold((f, f), |(a, b), v| (a.min(v), b.max(v))));
            Ok(MinMax { min, max })
        })())
    }).build()?;
    m.function("pct_change", |values: &[Value]| -> VmResult<f64> {
        to_vm_result(check_compute_perm().map(|()| {
            let (Some(fv), Some(lv)) = (values.first(), values.last()) else { return 0.0; };
            let (Some(first), Some(last)) = (val_to_f64(fv), val_to_f64(lv)) else { return 0.0; };
            if values.len() < 2 || !first.is_finite() || !last.is_finite() || first.abs() <= f64::EPSILON { 0.0 } else { ((last - first) / first) * 100.0 }
        }))
    }).build()?;
    ctx.install(m)
}
