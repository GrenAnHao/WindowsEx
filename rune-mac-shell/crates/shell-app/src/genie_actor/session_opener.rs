//! Opening and in-place updating of concurrent `Reversible` and `UnhideAndFocus` Genie sessions.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use shell_compositor::{GenieAnimationStyle, GenieLook, GenieRect, GenieSlotOpenParams};
use shell_win32::{
    GenieCloakPath, GeniePhase, GenieRegistry, GenieTarget, MinAnimateSuppressor,
    WindowAnimationStyle, WindowBgraSnapshot, global_genie_registry, is_window_minimized,
    query_window_normal_rect_px, try_cloak_via_layered_alpha, window_snapshot_body_is_dead,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::client::{reanchor_to_placement, snapshot_to_genie_rect};
use super::routing::{
    GenieSessionCommand, arm_delayed_pre_capture, ensure_genie_compositor, focus_uncloaked_window,
    is_suppressed_by_recent_explicit_min, minimize_hwnd_group, minimize_route_allows_live_wgc,
    resolve_collapse_snapshot, run_genie_session_bypass, run_unhide_handoff_gated,
};
use super::runtime_loop::ActorRuntimeState;
use super::scheduler::Frame0Gate;
use super::session::{
    ActiveGenieSession, ActiveSessionState, GenieSessionControllerImpl, UnhideSessionController,
};

fn current_genie_style(actor: &ActorRuntimeState) -> GenieAnimationStyle {
    match WindowAnimationStyle::from_u8(actor.animation_style.load(Ordering::Acquire)) {
        WindowAnimationStyle::Scale => GenieAnimationStyle::Scale,
        WindowAnimationStyle::Fade => GenieAnimationStyle::Fade,
        WindowAnimationStyle::Genie | WindowAnimationStyle::Off => GenieAnimationStyle::Genie,
    }
}

struct ParsedReversibleCmd {
    hwnd: isize,
    all_hwnds: Vec<isize>,
    caller_snapshot: Option<WindowBgraSnapshot>,
    relaunch_path: Option<PathBuf>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
    is_explicit: bool,
    cmd_target: GenieTarget,
    focus_gen: u64,
}

impl ParsedReversibleCmd {
    fn from_command(cmd: GenieSessionCommand) -> Self {
        match cmd {
            GenieSessionCommand::Minimize {
                primary_hwnd,
                all_hwnds,
                snapshot,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit,
            } => Self {
                hwnd: primary_hwnd,
                all_hwnds,
                caller_snapshot: snapshot,
                relaunch_path: None,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit,
                cmd_target: GenieTarget::Minimized,
                focus_gen: 0,
            },
            GenieSessionCommand::Restore {
                hwnd,
                relaunch_path,
                icon_rect,
                dock_hwnd,
                duration_ms,
                focus_gen,
            } => Self {
                hwnd,
                all_hwnds: Vec::new(),
                caller_snapshot: None,
                relaunch_path,
                icon_rect,
                dock_hwnd,
                duration_ms,
                is_explicit: true,
                cmd_target: GenieTarget::Restored,
                focus_gen,
            },
        }
    }
}

impl ActorRuntimeState {
    fn try_update_existing_reversible_session(
        &mut self,
        parsed: &mut ParsedReversibleCmd,
        duration: Duration,
        registry: &'static GenieRegistry,
    ) -> bool {
        let hwnd = parsed.hwnd;
        let Some(existing) = self.active_sessions.get_mut(&hwnd) else {
            return false;
        };
        match &mut existing.state {
            ActiveSessionState::Reversible(ctrl) => {
                existing.dock_hwnd = parsed.dock_hwnd;
                ctrl.icon_rect.set(parsed.icon_rect);
                if !parsed.all_hwnds.is_empty() {
                    ctrl.all_hwnds = std::mem::take(&mut parsed.all_hwnds);
                }
                if parsed.relaunch_path.is_some() {
                    ctrl.relaunch_path = parsed.relaunch_path.take();
                }
                if parsed.focus_gen != 0 {
                    ctrl.set_focus_gen(parsed.focus_gen);
                }
                let need_flip = match registry.peek(hwnd) {
                    GeniePhase::Animating { target, .. } => target != parsed.cmd_target,
                    GeniePhase::HandoffHold { .. } => parsed.cmd_target == GenieTarget::Minimized,
                    GeniePhase::Idle => false,
                };
                if need_flip {
                    let ir = parsed.icon_rect;
                    let _ = registry.request_flip_with_focus_gen(
                        hwnd,
                        duration,
                        Some((ir.x, ir.y, ir.w, ir.h)),
                        (parsed.focus_gen != 0).then_some(parsed.focus_gen),
                    );
                }
                true
            }
            ActiveSessionState::Unhide(ctrl) => {
                if parsed.cmd_target == GenieTarget::Restored {
                    existing.dock_hwnd = parsed.dock_hwnd;
                    ctrl.icon_rect = parsed.icon_rect;
                    if parsed.focus_gen != 0 {
                        ctrl.focus_gen = parsed.focus_gen;
                    }
                    return true;
                }
                if let Some(mut old) = self.active_sessions.remove(&hwnd) {
                    if let Some(comp) = self.compositor.as_mut() {
                        comp.close_slot(hwnd);
                    }
                    if let ActiveSessionState::Unhide(ref mut u) = old.state {
                        u.cleanup_handles();
                    }
                }
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_reversible_snapshot(
        &self,
        hwnd: isize,
        expanding: bool,
        is_explicit: bool,
        is_iconic_now: bool,
        caller_snapshot: Option<WindowBgraSnapshot>,
        registry: &'static GenieRegistry,
        dev: &ID3D11Device,
    ) -> Option<WindowBgraSnapshot> {
        if !expanding {
            return resolve_collapse_snapshot(
                hwnd,
                minimize_route_allows_live_wgc(is_explicit, is_iconic_now),
                is_iconic_now,
                caller_snapshot,
                registry,
                &self.cache,
                dev,
            );
        }
        let cached = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lookup(hwnd);
        match cached {
            Some(snap)
                if window_snapshot_body_is_dead(snap.width, snap.height, snap.w_px, &snap.bgra) =>
            {
                eprintln!(
                    "[shell-app] Genie cached snapshot for 0x{hwnd:X} is a dead frame; purging"
                );
                self.cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(hwnd);
                None
            }
            other => other,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_reversible_slot(
        &mut self,
        parsed: ParsedReversibleCmd,
        snapshot: WindowBgraSnapshot,
        target: GenieTarget,
        start_u: f32,
        generation: u64,
        registry: &'static GenieRegistry,
        dev: &ID3D11Device,
        now_tick: Instant,
    ) {
        let hwnd = parsed.hwnd;
        let win_rect = reanchor_to_placement(
            snapshot_to_genie_rect(&snapshot),
            snapshot.normal_rect_px,
            query_window_normal_rect_px(hwnd),
        );
        let look = GenieLook::for_window(win_rect, snapshot.is_maximized);
        let iconic_at_controller_start = is_window_minimized(hwnd);
        let (initial_path, cloak_token) = if parsed.is_explicit {
            if iconic_at_controller_start {
                match try_cloak_via_layered_alpha(hwnd) {
                    Some(tok) => (GenieCloakPath::LayeredAlpha, Some(tok)),
                    None => (GenieCloakPath::Uncloakable, None),
                }
            } else {
                (GenieCloakPath::LayeredAlpha, None)
            }
        } else {
            (GenieCloakPath::Uncloakable, None)
        };

        let anim_style = current_genie_style(self);
        let open_res = if let Some(compositor) = self.compositor.as_mut() {
            compositor
                .open_slot(
                    hwnd,
                    GenieSlotOpenParams {
                        initial_bgra: &snapshot.bgra,
                        tex_w: snapshot.width,
                        tex_h: snapshot.height,
                        initial_live_texture: None,
                        win: win_rect,
                        icon: parsed.icon_rect,
                        look,
                        initial_u: start_u,
                        style: anim_style,
                        reduce_motion: false,
                        insert_after_hwnd: parsed.dock_hwnd,
                    },
                )
                .map_err(|err| err.to_string())
        } else {
            Err("compositor unavailable during launch_reversible_slot".to_string())
        };
        if let Err(err) = open_res {
            eprintln!("[shell-app] GpuGenieCompositor::open_slot failed for 0x{hwnd:X}: {err}");
            if let Some(tok) = cloak_token {
                tok.restore();
            }
            run_genie_session_bypass(
                hwnd,
                &parsed.all_hwnds,
                target,
                parsed.relaunch_path.as_deref(),
                parsed.focus_gen,
                registry,
                now_tick,
                &mut self.delayed_pre_captures,
            );
            return;
        }

        let mut controller = GenieSessionControllerImpl::new(
            hwnd,
            parsed.all_hwnds,
            parsed.relaunch_path,
            registry,
            initial_path,
            cloak_token,
            start_u,
            iconic_at_controller_start,
            generation,
            target,
            parsed.icon_rect,
            parsed.focus_gen,
            Instant::now(),
        );
        let start_commands = controller.planner.on_session_start();
        controller.execute(start_commands, dev);
        let waits_vblank = controller.waits_vblank_after_frame0();
        if !waits_vblank {
            controller.after_frame0_done.set(true);
        }

        self.active_sessions.insert(
            hwnd,
            ActiveGenieSession {
                hwnd,
                dock_hwnd: parsed.dock_hwnd,
                snapshot,
                frame0_gate: Frame0Gate::for_new_session(waits_vblank),
                in_hold: false,
                state: ActiveSessionState::Reversible(controller),
            },
        );
    }

    pub(super) fn open_reversible_session(&mut self, cmd: GenieSessionCommand, now_tick: Instant) {
        let mut parsed = ParsedReversibleCmd::from_command(cmd);
        let hwnd = parsed.hwnd;
        if hwnd == 0 {
            if parsed.cmd_target == GenieTarget::Minimized && parsed.is_explicit {
                let _min_anim = MinAnimateSuppressor::acquire();
                minimize_hwnd_group(hwnd, &parsed.all_hwnds);
            }
            return;
        }

        self.pre_capture_at.remove(&hwnd);
        self.delayed_pre_captures.remove(&hwnd);
        if parsed.cmd_target == GenieTarget::Minimized {
            if !parsed.is_explicit
                && is_suppressed_by_recent_explicit_min(&self.recent_explicit_min, hwnd, now_tick)
            {
                return;
            }
            if parsed.is_explicit {
                self.recent_explicit_min.insert(hwnd, now_tick);
                for &h in &parsed.all_hwnds {
                    self.recent_explicit_min.insert(h, now_tick);
                }
            }
        } else {
            self.recent_explicit_min.remove(&hwnd);
        }

        let duration = Duration::from_millis(u64::from(parsed.duration_ms.max(80)));
        let registry: &'static GenieRegistry = global_genie_registry().as_ref();

        if self.try_update_existing_reversible_session(&mut parsed, duration, registry) {
            return;
        }

        let was_idle = registry.peek(hwnd) == GeniePhase::Idle;
        if was_idle {
            registry.begin_session(
                hwnd,
                parsed.cmd_target,
                parsed.cmd_target.origin_u(),
                duration,
            );
        }
        let Some((target, start_u, generation)) = registry.with(hwnd, |f| match f.phase() {
            GeniePhase::Animating {
                target,
                u,
                generation,
                ..
            } => Some((target, u, generation)),
            _ => None,
        }) else {
            registry.settle(hwnd, now_tick);
            return;
        };

        let is_iconic_now = is_window_minimized(hwnd);
        if was_idle
            && super::routing::should_skip_already_in_target_state(
                parsed.cmd_target,
                parsed.is_explicit,
                is_iconic_now,
            )
        {
            registry.settle(hwnd, now_tick);
            if parsed.cmd_target == GenieTarget::Restored {
                if shell_win32::is_focus_intent_current(parsed.focus_gen) {
                    focus_uncloaked_window(hwnd);
                }
                arm_delayed_pre_capture(&mut self.delayed_pre_captures, hwnd);
            }
            return;
        }
        if (start_u - target.u()).abs() <= f32::EPSILON {
            registry.settle_if_unchanged(hwnd, generation, now_tick);
            return;
        }

        let expanding = target == GenieTarget::Restored && start_u >= 0.5;
        let Some(dev) = ensure_genie_compositor(
            &mut self.overlay_lifecycle,
            &mut self.compositor,
            now_tick,
        )
        .map(|c| c.d3d11_device().clone()) else {
            run_genie_session_bypass(
                hwnd,
                &parsed.all_hwnds,
                target,
                parsed.relaunch_path.as_deref(),
                parsed.focus_gen,
                registry,
                now_tick,
                &mut self.delayed_pre_captures,
            );
            return;
        };

        let caller_snapshot = parsed.caller_snapshot.take();
        let Some(snapshot) = self.resolve_reversible_snapshot(
            hwnd,
            expanding,
            parsed.is_explicit,
            is_iconic_now,
            caller_snapshot,
            registry,
            &dev,
        ) else {
            run_genie_session_bypass(
                hwnd,
                &parsed.all_hwnds,
                target,
                parsed.relaunch_path.as_deref(),
                parsed.focus_gen,
                registry,
                now_tick,
                &mut self.delayed_pre_captures,
            );
            return;
        };

        self.launch_reversible_slot(
            parsed, snapshot, target, start_u, generation, registry, &dev, now_tick,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_unhide_session(
        &mut self,
        focus_hwnd: isize,
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        focus_gen: u64,
        now_tick: Instant,
    ) {
        self.pre_capture_at.remove(&focus_hwnd);
        self.recent_explicit_min.remove(&focus_hwnd);
        for &h in &unhide_hwnds {
            self.pre_capture_at.remove(&h);
            self.recent_explicit_min.remove(&h);
        }

        if let Some(existing) = self.active_sessions.get_mut(&focus_hwnd) {
            match &mut existing.state {
                ActiveSessionState::Unhide(ctrl) => {
                    existing.dock_hwnd = dock_hwnd;
                    ctrl.icon_rect = icon_rect;
                    if focus_gen != 0 {
                        ctrl.focus_gen = focus_gen;
                    }
                    return;
                }
                ActiveSessionState::Reversible(ctrl) => {
                    existing.dock_hwnd = dock_hwnd;
                    ctrl.icon_rect.set(icon_rect);
                    if focus_gen != 0 {
                        ctrl.set_focus_gen(focus_gen);
                    }
                    return;
                }
            }
        }

        let cached_snapshot = {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            guard.lookup(focus_hwnd)
        };
        let Some(snapshot) = cached_snapshot else {
            {
                let _min_anim = MinAnimateSuppressor::acquire();
                run_unhide_handoff_gated(
                    focus_hwnd,
                    &unhide_hwnds,
                    &z_order_back_to_front,
                    focus_gen,
                );
            }
            arm_delayed_pre_capture(&mut self.delayed_pre_captures, focus_hwnd);
            return;
        };

        let win_rect = snapshot_to_genie_rect(&snapshot);
        let look = GenieLook::for_window(win_rect, snapshot.is_maximized);

        let anim_style = current_genie_style(self);
        let Some(comp) = ensure_genie_compositor(
            &mut self.overlay_lifecycle,
            &mut self.compositor,
            now_tick,
        ) else {
            {
                let _min_anim = MinAnimateSuppressor::acquire();
                run_unhide_handoff_gated(
                    focus_hwnd,
                    &unhide_hwnds,
                    &z_order_back_to_front,
                    focus_gen,
                );
            }
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(focus_hwnd);
            for &h in &unhide_hwnds {
                guard.remove(h);
            }
            arm_delayed_pre_capture(&mut self.delayed_pre_captures, focus_hwnd);
            return;
        };

        if let Err(err) = comp.open_slot(
            focus_hwnd,
            GenieSlotOpenParams {
                initial_bgra: &snapshot.bgra,
                tex_w: snapshot.width,
                tex_h: snapshot.height,
                initial_live_texture: None,
                win: win_rect,
                icon: icon_rect,
                look,
                initial_u: 1.0,
                style: anim_style,
                reduce_motion: false,
                insert_after_hwnd: dock_hwnd,
            },
        ) {
            eprintln!(
                "[shell-app] GpuGenieCompositor::open_slot (unhide) failed for 0x{focus_hwnd:X}: {err}"
            );
            {
                let _min_anim = MinAnimateSuppressor::acquire();
                run_unhide_handoff_gated(
                    focus_hwnd,
                    &unhide_hwnds,
                    &z_order_back_to_front,
                    focus_gen,
                );
            }
            arm_delayed_pre_capture(&mut self.delayed_pre_captures, focus_hwnd);
            return;
        }

        let ctrl = UnhideSessionController::new(
            focus_hwnd,
            unhide_hwnds,
            z_order_back_to_front,
            icon_rect,
            duration_ms,
            focus_gen,
            Instant::now(),
        );
        self.active_sessions.insert(
            focus_hwnd,
            ActiveGenieSession {
                hwnd: focus_hwnd,
                dock_hwnd,
                snapshot,
                frame0_gate: Frame0Gate::Done,
                in_hold: false,
                state: ActiveSessionState::Unhide(ctrl),
            },
        );
    }
}
