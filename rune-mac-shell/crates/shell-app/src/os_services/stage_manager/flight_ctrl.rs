//! Interruptible 3D flight transition controller ([`ActiveFlightController`]) split from [`super::cloak`].

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use shell_ui::{
    GroupPose3D, Rect2D, SidebarEdge, Spring1D, StageBadgeInput, StageBadgeLayout,
    StageCardInput, StageCardLayout, StageManagerEngine, StageSpringPreset, WindowFlightEndpoints,
    WindowFlightSample, compute_group_badges_layout_with_card, compute_group_cards_layout,
    compute_group_pose, evaluate_flight_frame_with_arc_amp,
};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;

use super::cloak::FlightHandoffPolicy;
use super::wgc_capture::WgcCapturePool;

/// Per-card custom sidebar pose/layout/badge override aligning 3D flight endpoints 1:1 with
/// `solve_stage_fan_group` (eliminating start/end frame snap jumps across collapsed & fanned modes).
#[derive(Clone, Debug)]
pub(super) struct CustomCardFlightSpec {
    pub(super) pose: GroupPose3D,
    pub(super) card: StageCardLayout,
    pub(super) badges: Vec<StageBadgeLayout>,
}

/// Maximum hold window after flight arrival for non-prewarmable (ULW / elevated UIPI / GPUI) windows
/// before fading out the flight cover if WGC has not yet emitted a fresh post-restore frame.
const NON_PREWARMABLE_HOLD_MAX_MS: u64 = 280;
const NON_PREWARMABLE_HOLD_MAX_FRAMES: u8 = 28;

/// Preset/physics parameters governing one group flight launch.
#[derive(Clone, Copy, Debug)]
pub(super) struct FlightLaunchStyle {
    pub(super) spring_preset: StageSpringPreset,
    pub(super) arc_amp: f32,
    pub(super) is_single_extract: bool,
}

/// Active proxy window entry in a bidirectional 3D flight transition.
pub(super) struct ActiveFlightWindow {
    pub(super) hwnd: isize,
    /// Overflow/popup HWNDs synchronized at arrival & exit alongside this visual card.
    pub(super) companion_hwnds: Vec<isize>,
    pub(super) monitor: String,
    pub(super) is_incoming: bool,
    pub(super) policy: FlightHandoffPolicy,
    pub(super) arc_amp: f32,
    pub(super) spring: Spring1D,
    pub(super) endpoints: WindowFlightEndpoints,
    pub(super) srv: ID3D11ShaderResourceView,
    pub(super) has_thumbnail: bool,
    pub(super) badges: Vec<StageBadgeLayout>,
    pub(super) finished_committed: bool,
    pub(super) landed_at: Option<Instant>,
    pub(super) hold_until: Option<Instant>,
}

/// Evaluates all in-flight 3D proxy transitions on `T4` (velocity-preserving reversal + WGC hold).
#[derive(Default)]
pub(super) struct ActiveFlightController {
    pub(super) flights: Vec<ActiveFlightWindow>,
    hold_frames_after_commit: HashMap<isize, u8>,
}

impl ActiveFlightController {
    #[inline]
    pub(super) fn is_animating(&self) -> bool {
        !self.flights.is_empty() || !self.hold_frames_after_commit.is_empty()
    }

    #[inline]
    pub(super) fn is_animating_monitor(&self, monitor: &str) -> bool {
        self.flights.iter().any(|f| f.monitor == monitor)
    }

    pub(super) fn flying_hwnds(&self) -> HashSet<isize> {
        self.flights.iter().map(|f| f.hwnd).collect()
    }

    /// Immediately removes a closed/purged window from active flight animations & landing holds.
    pub(super) fn remove_hwnd(&mut self, hwnd: isize) {
        self.flights.retain(|f| f.hwnd != hwnd);
        for f in &mut self.flights {
            f.companion_hwnds.retain(|&h| h != hwnd);
        }
        self.hold_frames_after_commit.remove(&hwnd);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch_group_flight(
        &mut self,
        monitor: &str,
        slot_rect_dip: Rect2D,
        edge: SidebarEdge,
        hover_t: f32,
        is_incoming: bool,
        cards: &[StageCardInput],
        all_group_hwnds: &[isize],
        badges_in: &[StageBadgeInput],
        srvs: &HashMap<isize, ID3D11ShaderResourceView>,
        policies: &HashMap<isize, FlightHandoffPolicy>,
        fallback_srv: &ID3D11ShaderResourceView,
        style: FlightLaunchStyle,
        reduce_motion: bool,
        custom_cards: Option<&[CustomCardFlightSpec]>,
    ) {
        let per_card_specs = match custom_cards {
            Some(specs) if !specs.is_empty() => specs.to_vec(),
            _ => build_fallback_flight_specs(slot_rect_dip, edge, hover_t, cards, badges_in),
        };
        let solved_set: HashSet<isize> = per_card_specs.iter().map(|s| s.card.hwnd).collect();
        let extra_companions: Vec<isize> = all_group_hwnds
            .iter()
            .copied()
            .filter(|h| !solved_set.contains(h))
            .collect();
        let start_tc = if is_incoming { 0.0 } else { 1.0 };
        let target_tc = if is_incoming { 1.0 } else { 0.0 };

        for spec in per_card_specs {
            let card = spec.card;
            let pose = spec.pose;
            let policy = policies
                .get(&card.hwnd)
                .copied()
                .unwrap_or(FlightHandoffPolicy::PreWarmedStandard);
            let endpoints = WindowFlightEndpoints {
                hwnd: card.hwnd,
                card_index: card.card_index,
                edge,
                side_pose: pose,
                side_card: card,
                desk_rect_dip: cards
                    .iter()
                    .find(|c| c.hwnd == card.hwnd)
                    .map(|c| c.desktop_rect_dip)
                    .unwrap_or(slot_rect_dip),
            };
            let companions = if card.card_index == 0 {
                extra_companions.clone()
            } else {
                Vec::new()
            };
            let card_badges = spec.badges;

            self.hold_frames_after_commit.remove(&card.hwnd);
            if let Some(existing) = self.flights.iter_mut().find(|f| f.hwnd == card.hwnd) {
                existing.monitor = monitor.to_string();
                existing.is_incoming = is_incoming;
                existing.companion_hwnds = companions;
                existing.policy = policy;
                existing.arc_amp = style.arc_amp;
                existing.endpoints = endpoints;
                existing.badges = card_badges;
                if let Some(s) = srvs.get(&card.hwnd) {
                    existing.srv = s.clone();
                    existing.has_thumbnail = true;
                }
                existing.finished_committed = false;
                existing.landed_at = None;
                existing.hold_until = None;
                let sp = Spring1D::flight_for_preset(
                    existing.spring.value,
                    card.card_index,
                    is_incoming,
                    style.is_single_extract,
                    style.spring_preset,
                );
                existing.spring.stiffness = sp.stiffness;
                existing.spring.damping = sp.damping;
                existing.spring.set_target(target_tc);
                if reduce_motion {
                    existing.spring.snap(target_tc);
                }
                continue;
            }

            let mut spring = Spring1D::flight_for_preset(
                start_tc,
                card.card_index,
                is_incoming,
                style.is_single_extract,
                style.spring_preset,
            );
            spring.set_target(target_tc);
            if reduce_motion {
                spring.snap(target_tc);
            }
            let (srv, has_thumbnail) = match srvs.get(&card.hwnd) {
                Some(s) => (s.clone(), true),
                None => (fallback_srv.clone(), false),
            };
            self.flights.push(ActiveFlightWindow {
                hwnd: card.hwnd,
                companion_hwnds: companions,
                monitor: monitor.to_string(),
                is_incoming,
                policy,
                arc_amp: style.arc_amp,
                spring,
                endpoints,
                srv,
                has_thumbnail,
                badges: card_badges,
                finished_committed: false,
                landed_at: None,
                hold_until: None,
            });
        }
    }

    pub(super) fn tick(
        &mut self,
        dt: f32,
        reduce_motion: bool,
        wgc: &WgcCapturePool,
        now: Instant,
    ) -> (Vec<(String, Vec<isize>)>, Vec<isize>) {
        let mut arrived_in_by_mon: HashMap<String, Vec<isize>> = HashMap::new();
        let mut arrived_out = Vec::new();

        for f in &self.flights {
            if f.finished_committed && f.is_incoming {
                let release_early = f.hold_until.is_some_and(|dl| now >= dl)
                    || f.landed_at
                        .is_some_and(|t| wgc.has_fresh_frame_since(f.hwnd, t));
                if release_early
                    && let Some(rem) = self.hold_frames_after_commit.get_mut(&f.hwnd)
                {
                    *rem = (*rem).min(2);
                }
            }
        }

        self.hold_frames_after_commit.retain(|_, frames| {
            *frames = frames.saturating_sub(1);
            *frames > 0
        });

        let mut pending_incoming_mons: HashMap<String, bool> = HashMap::new();
        for f in &mut self.flights {
            let mut moving = f.spring.tick(dt, reduce_motion);
            if moving
                && !reduce_motion
                && (f.spring.value - f.spring.target).abs() < 0.005
                && f.spring.velocity.abs() < 0.06
            {
                f.spring.snap(f.spring.target);
                moving = false;
            }
            if !f.finished_committed {
                if f.is_incoming {
                    let all_ready = pending_incoming_mons
                        .entry(f.monitor.clone())
                        .or_insert(true);
                    if moving {
                        *all_ready = false;
                    }
                } else if !moving {
                    f.finished_committed = true;
                    arrived_out.push(f.hwnd);
                    arrived_out.extend_from_slice(&f.companion_hwnds);
                }
            }
        }

        // Atomic group landing per monitor: commit all incoming cards together in strict
        // back-to-front order (`card_index` descending -> `card_index == 0` frontmost last)
        // so companion cards never steal focus from the frontmost stage leader on staggered frames.
        for (mon, all_ready) in pending_incoming_mons {
            if !all_ready {
                continue;
            }
            let mut indices: Vec<usize> = self
                .flights
                .iter()
                .enumerate()
                .filter_map(|(idx, f)| {
                    (f.is_incoming && !f.finished_committed && f.monitor == mon).then_some(idx)
                })
                .collect();
            indices.sort_by(|&a, &b| {
                self.flights[b]
                    .endpoints
                    .card_index
                    .cmp(&self.flights[a].endpoints.card_index)
            });
            let list = arrived_in_by_mon.entry(mon).or_default();
            let mut extra_back_companions = Vec::new();
            for &idx in &indices {
                let f = &mut self.flights[idx];
                f.finished_committed = true;
                f.landed_at = Some(now);
                if f.policy == FlightHandoffPolicy::NonPrewarmableHold180ms && !reduce_motion {
                    f.hold_until = Some(now + Duration::from_millis(NON_PREWARMABLE_HOLD_MAX_MS));
                    self.hold_frames_after_commit
                        .insert(f.hwnd, NON_PREWARMABLE_HOLD_MAX_FRAMES);
                } else {
                    self.hold_frames_after_commit.insert(f.hwnd, 2);
                }
                extra_back_companions.extend_from_slice(&f.companion_hwnds);
            }
            for h in extra_back_companions {
                if !list.contains(&h) {
                    list.push(h);
                }
            }
            for &idx in &indices {
                let h = self.flights[idx].hwnd;
                if !list.contains(&h) {
                    list.push(h);
                }
            }
        }

        self.flights.retain(|f| {
            if !f.finished_committed {
                return true;
            }
            f.is_incoming && self.hold_frames_after_commit.contains_key(&f.hwnd)
        });
        (arrived_in_by_mon.into_iter().collect(), arrived_out)
    }

    pub(super) fn evaluate_for_monitor(
        &self,
        monitor: &str,
    ) -> Vec<(&ActiveFlightWindow, WindowFlightSample, f32)> {
        self.flights
            .iter()
            .filter(|f| f.monitor == monitor)
            .map(|f| {
                let sample = evaluate_flight_frame_with_arc_amp(
                    &f.endpoints,
                    f.spring.value,
                    f.is_incoming,
                    f.arc_amp,
                );
                let opacity = if f.finished_committed && f.is_incoming {
                    match self.hold_frames_after_commit.get(&f.hwnd).copied() {
                        Some(0 | 1) => 0.45,
                        _ => 1.0,
                    }
                } else {
                    1.0
                };
                (f, sample, opacity)
            })
            .collect()
    }
}

/// Orders landing HWNDs strictly back-to-front according to `monitor`'s authoritative
/// `active_stage` window stack (placing any `owned_popups` right above their owner window)
/// and resolves the true frontmost stage leader for focus activation.
pub fn resolve_landing_zorder_and_focus(
    engine: &StageManagerEngine,
    monitor: &str,
    arrived_hwnds: &[isize],
) -> (Vec<isize>, Option<isize>) {
    if arrived_hwnds.is_empty() {
        return (Vec::new(), None);
    }
    let arrived_set: HashSet<isize> = arrived_hwnds.iter().copied().collect();
    let mut ordered = Vec::with_capacity(arrived_hwnds.len());
    let mut seen = HashSet::with_capacity(arrived_hwnds.len());
    let mut best_focus: Option<isize> = None;

    if let Some(ws) = engine.workspaces.get(monitor)
        && let Some(aid) = ws.active_stage
        && let Some(group) = ws.groups.get(&aid)
    {
        for &win_h in &group.windows {
            let owner_arrived = arrived_set.contains(&win_h);
            if owner_arrived && seen.insert(win_h) {
                ordered.push(win_h);
                best_focus = Some(win_h);
            }
            if let Some(rec) = engine.windows.get(&win_h) {
                for &popup_h in &rec.owned_popups {
                    if popup_h != 0
                        && (owner_arrived || arrived_set.contains(&popup_h))
                        && seen.insert(popup_h)
                    {
                        ordered.push(popup_h);
                        if best_focus == Some(win_h) {
                            best_focus = Some(popup_h);
                        }
                    }
                }
            }
        }
    }

    for &h in arrived_hwnds {
        if h != 0 && seen.insert(h) {
            ordered.push(h);
        }
    }
    let focus = best_focus.or_else(|| ordered.last().copied());
    (ordered, focus)
}

fn build_fallback_flight_specs(
    slot_rect_dip: Rect2D,
    edge: SidebarEdge,
    hover_t: f32,
    cards: &[StageCardInput],
    badges_in: &[StageBadgeInput],
) -> Vec<CustomCardFlightSpec> {
    let p = compute_group_pose(slot_rect_dip, edge, hover_t);
    let (_, sc) = compute_group_cards_layout(cards, slot_rect_dip, edge, hover_t);
    let sb = compute_group_badges_layout_with_card(
        badges_in,
        slot_rect_dip,
        edge,
        hover_t,
        sc.last(),
    );
    sc.into_iter()
        .map(|card| {
            let badges = if card.card_index == 0 {
                sb.clone()
            } else {
                Vec::new()
            };
            CustomCardFlightSpec {
                pose: p,
                card,
                badges,
            }
        })
        .collect()
}
