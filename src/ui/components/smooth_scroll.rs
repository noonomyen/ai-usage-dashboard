use std::time::Instant;

use gpui::{Point, ScrollEvent, ScrollHandle, Window, px};

use crate::config::LayoutDirection;

pub struct SmoothScrollState {
    pub handle: ScrollHandle,
    target_x: f32,
    target_y: f32,
    current_x: f32,
    current_y: f32,
    animating: bool,
    last_tick: Option<Instant>,
}

impl Default for SmoothScrollState {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScrollState {
    pub fn new() -> Self {
        Self {
            handle: ScrollHandle::new(),
            target_x: 0.0,
            target_y: 0.0,
            current_x: 0.0,
            current_y: 0.0,
            animating: false,
            last_tick: None,
        }
    }

    fn sanitize_offsets(&mut self) -> bool {
        let mut reset = false;
        for field in [
            &mut self.current_x,
            &mut self.current_y,
            &mut self.target_x,
            &mut self.target_y,
        ] {
            if !field.is_finite() {
                *field = 0.0;
                reset = true;
            }
        }
        if reset {
            self.animating = false;
            self.last_tick = None;
        }
        reset
    }

    fn finite_or_zero(v: f32) -> f32 {
        if v.is_finite() { v } else { 0.0 }
    }

    pub fn on_scroll_wheel(&mut self, event: &ScrollEvent, layout: LayoutDirection) -> bool {
        let sanitized = self.sanitize_offsets();
        let delta = event.delta.pixel_delta(px(22.));
        let max = self.handle.max_offset();
        let max_x = Self::finite_or_zero(f32::from(max.x)).max(0.0);
        let max_y = Self::finite_or_zero(f32::from(max.y)).max(0.0);

        if max_x <= 0.0 && max_y <= 0.0 {
            let handle_off = self.handle.offset();
            let changed = sanitized
                || self.target_x != 0.0
                || self.target_y != 0.0
                || self.current_x != 0.0
                || self.current_y != 0.0
                || self.animating
                || f32::from(handle_off.x) != 0.0
                || f32::from(handle_off.y) != 0.0;
            self.target_x = 0.0;
            self.target_y = 0.0;
            self.current_x = 0.0;
            self.current_y = 0.0;
            self.animating = false;
            self.last_tick = None;
            if changed {
                self.apply_offset();
            }
            return changed;
        }

        if !self.animating {
            let cur = self.handle.offset();
            self.current_x = Self::finite_or_zero(f32::from(cur.x));
            self.current_y = Self::finite_or_zero(f32::from(cur.y));
            self.target_x = self.current_x;
            self.target_y = self.current_y;
        }

        let dx = f32::from(delta.x);
        let dy = f32::from(delta.y);
        let (step_x, step_y) =
            compute_scroll_step(dx, dy, max_x, max_y, event.modifiers.shift, layout);

        let next_x = (self.target_x + step_x).clamp(-max_x, 0.0);
        let next_y = (self.target_y + step_y).clamp(-max_y, 0.0);
        if (next_x - self.target_x).abs() < 1e-4
            && (next_y - self.target_y).abs() < 1e-4
            && !self.animating
        {
            return sanitized;
        }

        self.target_x = next_x;
        self.target_y = next_y;
        if !self.animating {
            self.last_tick = Some(Instant::now());
        }
        self.animating = true;
        true
    }

    pub fn step_animation(&mut self, window: &mut Window) {
        if self.sanitize_offsets() {
            self.apply_offset();
            return;
        }
        if !self.animating {
            return;
        }
        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
            .unwrap_or(1.0 / 60.0);
        self.last_tick = Some(now);

        let max = self.handle.max_offset();
        let max_x = Self::finite_or_zero(f32::from(max.x)).max(0.0);
        let max_y = Self::finite_or_zero(f32::from(max.y)).max(0.0);

        self.target_x = self.target_x.clamp(-max_x, 0.0);
        self.target_y = self.target_y.clamp(-max_y, 0.0);

        let diff_x = self.target_x - self.current_x;
        let diff_y = self.target_y - self.current_y;
        if diff_x.abs() < 0.5 && diff_y.abs() < 0.5 {
            self.current_x = self.target_x;
            self.current_y = self.target_y;
            self.animating = false;
            self.last_tick = None;
        } else {
            let alpha = 1.0 - (-20.0 * dt).exp();
            self.current_x += diff_x * alpha;
            self.current_y += diff_y * alpha;
            if self.sanitize_offsets() {
                self.apply_offset();
                return;
            }
            window.request_animation_frame();
        }
        self.apply_offset();
    }

    pub fn clamp_to_bounds(&mut self) {
        let sanitized = self.sanitize_offsets();
        let max = self.handle.max_offset();
        let max_x = Self::finite_or_zero(f32::from(max.x)).max(0.0);
        let max_y = Self::finite_or_zero(f32::from(max.y)).max(0.0);
        let next_tx = self.target_x.clamp(-max_x, 0.0);
        let next_ty = self.target_y.clamp(-max_y, 0.0);
        let next_cx = self.current_x.clamp(-max_x, 0.0);
        let next_cy = self.current_y.clamp(-max_y, 0.0);
        if sanitized
            || (next_cx - self.current_x).abs() > 0.1
            || (next_cy - self.current_y).abs() > 0.1
            || (next_tx - self.target_x).abs() > 0.1
            || (next_ty - self.target_y).abs() > 0.1
        {
            self.target_x = next_tx;
            self.target_y = next_ty;
            self.current_x = next_cx;
            self.current_y = next_cy;
            self.apply_offset();
        }
    }

    pub fn sync_from_handle(&mut self) {
        let cur = self.handle.offset();
        self.current_x = Self::finite_or_zero(f32::from(cur.x));
        self.current_y = Self::finite_or_zero(f32::from(cur.y));
        self.target_x = self.current_x;
        self.target_y = self.current_y;
        self.animating = false;
        self.last_tick = None;
    }

    fn apply_offset(&self) {
        self.handle
            .set_offset(Point::new(px(self.current_x), px(self.current_y)));
    }
}

pub fn compute_scroll_step(
    delta_x: f32,
    delta_y: f32,
    max_x: f32,
    max_y: f32,
    shift: bool,
    layout: LayoutDirection,
) -> (f32, f32) {
    let dx = if delta_x.is_finite() { delta_x } else { 0.0 };
    let dy = if delta_y.is_finite() { delta_y } else { 0.0 };
    match layout {
        LayoutDirection::Vertical => (0.0, if max_y > 0.0 { dy } else { 0.0 }),
        LayoutDirection::Horizontal => {
            if dx.abs() > 0.01 {
                (
                    if max_x > 0.0 { dx } else { 0.0 },
                    if max_y > 0.0 { dy } else { 0.0 },
                )
            } else if max_y > 0.0 && !shift {
                (0.0, dy)
            } else if max_x > 0.0 {
                (dy, 0.0)
            } else {
                (0.0, 0.0)
            }
        }
    }
}
