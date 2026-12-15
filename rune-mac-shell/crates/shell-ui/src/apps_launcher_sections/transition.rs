use std::time::Duration;

use rune::Tx;

use crate::motion::PANEL_POP_INITIAL_SCALE;

use super::state::AppsLauncherState;

const LAUNCHPAD_OPEN_SECS: f32 = 0.24;
const LAUNCHPAD_CLOSE_SECS: f32 = 0.17;
const COMPACT_OPEN_SECS: f32 = 0.16;
const COMPACT_CLOSE_SECS: f32 = 0.13;
const REDUCE_MOTION_FADE_SECS: f32 = 0.075;
const MAX_POLL_DT_SECS: f64 = 0.05;
const FULLSCREEN_OPEN_INITIAL_SCALE: f32 = 1.08;
const FULLSCREEN_CLOSE_TARGET_SCALE: f32 = 1.07;
const COMPACT_CLOSE_TARGET_SCALE: f32 = 0.96;

/// Active open/close transition phase for [`AppsLauncherState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchpadAnimPhase {
    #[default]
    Idle,
    Opening,
    Closing,
}

#[inline]
pub(crate) fn eval_launchpad_transition(
    progress: f32,
    fullscreen: bool,
    reduce_motion: bool,
    closing: bool,
) -> (f32, f32, f32) {
    let p = progress.clamp(0.0, 1.0);
    if reduce_motion {
        return (1.0, p, p);
    }
    if fullscreen {
        if closing {
            let e = p * p * (3.0 - 2.0 * p);
            let scale = FULLSCREEN_CLOSE_TARGET_SCALE + (1.0 - FULLSCREEN_CLOSE_TARGET_SCALE) * e;
            (scale, e, e)
        } else {
            let inv = 1.0 - p;
            let e_content = 1.0 - inv * inv * inv;
            let e_backdrop = 1.0 - inv * inv;
            let scale =
                FULLSCREEN_OPEN_INITIAL_SCALE + (1.0 - FULLSCREEN_OPEN_INITIAL_SCALE) * e_content;
            (scale, e_content, e_backdrop)
        }
    } else if closing {
        let e = p * p * (3.0 - 2.0 * p);
        let scale = COMPACT_CLOSE_TARGET_SCALE + (1.0 - COMPACT_CLOSE_TARGET_SCALE) * e;
        (scale, e, e)
    } else {
        let inv = 1.0 - p;
        let e = 1.0 - inv * inv * inv;
        let scale = PANEL_POP_INITIAL_SCALE + (1.0 - PANEL_POP_INITIAL_SCALE) * e;
        (scale, e, e)
    }
}

#[inline]
fn transition_duration_secs(fullscreen: bool, reduce_motion: bool, closing: bool) -> f32 {
    if reduce_motion {
        REDUCE_MOTION_FADE_SECS
    } else if fullscreen {
        if closing {
            LAUNCHPAD_CLOSE_SECS
        } else {
            LAUNCHPAD_OPEN_SECS
        }
    } else if closing {
        COMPACT_CLOSE_SECS
    } else {
        COMPACT_OPEN_SECS
    }
}

/// Frame-driven open/close transition stepper for Launchpad & compact Apps Launcher.
/// Returns `false` with zero wakeups while [`LaunchpadAnimPhase::Idle`].
pub fn apps_launcher_poll(s: &mut AppsLauncherState, now: f64, tx: &mut Tx) -> bool {
    let phase = s.anim_phase;
    if phase == LaunchpadAnimPhase::Idle {
        return false;
    }

    let dt = s
        .anim_last_now
        .map(|prev| (now - prev).clamp(0.0, MAX_POLL_DT_SECS))
        .unwrap_or(1.0 / 120.0) as f32;
    s.anim_last_now = Some(now);

    let closing = phase == LaunchpadAnimPhase::Closing;
    let duration = transition_duration_secs(s.fullscreen_launchpad, s.reduce_motion, closing);
    let step = (dt / duration.max(1e-3)).max(0.0);

    match phase {
        LaunchpadAnimPhase::Idle => false,
        LaunchpadAnimPhase::Opening => {
            s.anim_progress = (s.anim_progress + step).min(1.0);
            if s.anim_progress >= 1.0 - 1e-4 {
                s.anim_phase = LaunchpadAnimPhase::Idle;
                s.anim_progress = 1.0;
                s.anim_last_now = None;
                s.backdrop_opacity = 1.0;
                s.enter_scale.snap(1.0);
                s.enter_opacity.snap(1.0);
                tx.live_only();
                return true;
            }
            let (scale, opacity, bd_op) = eval_launchpad_transition(
                s.anim_progress,
                s.fullscreen_launchpad,
                s.reduce_motion,
                false,
            );
            s.enter_scale.snap(scale);
            s.enter_opacity.snap(opacity);
            s.backdrop_opacity = bd_op;
            tx.live_only();
            tx.wake_after(Duration::ZERO);
            true
        }
        LaunchpadAnimPhase::Closing => {
            s.anim_progress = (s.anim_progress - step).max(0.0);
            if s.anim_progress <= 1e-4 {
                let on_done = s.callbacks.on_close_complete.clone();
                s.finish_close_state();
                if let Some(cb) = on_done {
                    cb();
                }
                return true;
            }
            let (scale, opacity, bd_op) = eval_launchpad_transition(
                s.anim_progress,
                s.fullscreen_launchpad,
                s.reduce_motion,
                true,
            );
            s.enter_scale.snap(scale);
            s.enter_opacity.snap(opacity);
            s.backdrop_opacity = bd_op;
            tx.live_only();
            tx.wake_after(Duration::ZERO);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rune::Env;

    use crate::apps_launcher::{AppsLauncherCallbacks, AppsLauncherItem, apps_launcher_view};
    use super::super::model::AppsLauncherCategory;

    use super::*;

    fn test_runtime(st: AppsLauncherState) -> rune::Runtime<AppsLauncherState> {
        let sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, apps_launcher_view, sz, Env::new(true, 1.0));
        rt.poll = Some(apps_launcher_poll);
        rt
    }

    #[test]
    fn launchpad_open_and_close_transitions_animate_and_settle_to_idle() {
        let closed_count = Arc::new(AtomicUsize::new(0));
        let closed_cb = Arc::clone(&closed_count);

        let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
            on_close_complete: Some(Arc::new(move || {
                closed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        });
        st.set_fullscreen_launchpad(true);
        st.set_viewport_size_dip(1440.0, 900.0);
        st.set_all_apps(vec![AppsLauncherItem::new(
            "a1",
            "App",
            AppsLauncherCategory::Productivity,
        )]);
        st.reset_for_open();

        assert_eq!(st.anim_phase, LaunchpadAnimPhase::Opening);
        assert!(st.enter_scale.get() > 1.05);
        assert_eq!(st.enter_opacity.get(), 0.0);
        assert_eq!(st.current_backdrop_opacity(), 0.0);

        let mut rt = test_runtime(st);
        for _ in 0..5 {
            rt.frame(0.016);
        }
        assert!(rt.state.enter_opacity.get() > 0.1 && rt.state.enter_opacity.get() < 1.0);
        assert!(rt.state.current_backdrop_opacity() > 0.1);

        for _ in 0..20 {
            rt.frame(0.025);
        }
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Idle);
        assert!((rt.state.enter_scale.get() - 1.0).abs() < 1e-4);
        assert!((rt.state.enter_opacity.get() - 1.0).abs() < 1e-4);
        assert!((rt.state.current_backdrop_opacity() - 1.0).abs() < 1e-4);

        // Close transition smoothly fades out and fires `on_close_complete` once at end.
        rt.update(|s, _| s.begin_close());
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Closing);
        for _ in 0..3 {
            rt.frame(0.025);
        }
        assert_eq!(closed_count.load(Ordering::SeqCst), 0);
        assert!(rt.state.enter_opacity.get() < 0.99);

        for _ in 0..20 {
            rt.frame(0.025);
        }
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Idle);
        assert!(!rt.state.is_open);
        assert_eq!(rt.state.enter_opacity.get(), 0.0);
        assert_eq!(rt.state.current_backdrop_opacity(), 0.0);
        assert_eq!(closed_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn launchpad_interrupting_close_resumes_open_and_reduce_motion_locks_scale() {
        let closed_count = Arc::new(AtomicUsize::new(0));
        let closed_cb = Arc::clone(&closed_count);

        let mut st = AppsLauncherState::new(AppsLauncherCallbacks {
            on_close_complete: Some(Arc::new(move || {
                closed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        });
        st.set_fullscreen_launchpad(true);
        st.snap_open_settled();

        let mut rt = test_runtime(st);
        rt.frame(0.0);
        rt.update(|s, _| s.begin_close());
        rt.frame(0.03);
        rt.frame(0.03);
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Closing);

        rt.update(|s, _| s.resume_open_from_closing());
        for _ in 0..20 {
            rt.frame(0.025);
        }
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Idle);
        assert!(rt.state.is_open);
        assert_eq!(rt.state.enter_opacity.get(), 1.0);
        assert_eq!(closed_count.load(Ordering::SeqCst), 0);

        // Reduce motion disables scale travel while fading smoothly within 80 ms.
        rt.update(|s, _| {
            s.set_reduce_motion(true);
            s.begin_close();
        });
        rt.frame(0.02);
        assert_eq!(rt.state.enter_scale.get(), 1.0);
        for _ in 0..6 {
            rt.frame(0.02);
        }
        assert_eq!(rt.state.anim_phase, LaunchpadAnimPhase::Idle);
        assert_eq!(closed_count.load(Ordering::SeqCst), 1);
    }
}
