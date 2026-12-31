use crate::config::{
    HorizontalAnchor, LayoutDirection, PositionConfig, PositionMode, SizingConfig, SizingMode,
    VerticalAnchor,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowDimensions {
    pub width: f32,
    pub height: f32,
}

fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

pub fn initial_window_size(sizing: &SizingConfig) -> WindowDimensions {
    WindowDimensions {
        width: finite_or(sizing.width, 390.0).max(220.0),
        height: finite_or(sizing.height, 260.0).max(120.0),
    }
}

pub fn clamped_initial_window_size(
    sizing: &SizingConfig,
    position: &PositionConfig,
    display_size: Option<(f32, f32)>,
) -> WindowDimensions {
    let init = initial_window_size(sizing);
    let (max_w, max_h) = effective_max_bounds(sizing, position, display_size);
    WindowDimensions {
        width: init.width.clamp(220.0, max_w.max(220.0)),
        height: init.height.clamp(120.0, max_h.max(120.0)),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn clamp_measured_window_size(
    layout: LayoutDirection,
    sizing: &SizingConfig,
    position: &PositionConfig,
    display_size: Option<(f32, f32)>,
    chrome_w: f32,
    chrome_h: f32,
    content_w: f32,
    content_h: f32,
) -> WindowDimensions {
    if sizing.mode == SizingMode::Fixed {
        return clamped_initial_window_size(sizing, position, display_size);
    }

    let (max_w, max_h) = effective_max_bounds(sizing, position, display_size);
    let safe_chrome_w = finite_or(chrome_w, 0.0).max(0.0);
    let safe_chrome_h = finite_or(chrome_h, 0.0).max(0.0);
    let safe_content_w = finite_or(content_w, 0.0).max(0.0);
    let safe_content_h = finite_or(content_h, 0.0).max(0.0);
    let measured_h = (safe_chrome_h + safe_content_h).ceil();

    match layout {
        LayoutDirection::Vertical => WindowDimensions {
            width: finite_or(sizing.width, 390.0).clamp(220.0, max_w.max(220.0)),
            height: measured_h.clamp(120.0, max_h.max(120.0)),
        },
        LayoutDirection::Horizontal => {
            let measured_w = (safe_chrome_w + safe_content_w).ceil();
            WindowDimensions {
                width: measured_w.clamp(220.0, max_w.max(220.0)),
                height: measured_h.clamp(120.0, max_h.max(120.0)),
            }
        }
    }
}

pub fn effective_max_bounds(
    sizing: &SizingConfig,
    position: &PositionConfig,
    display_size: Option<(f32, f32)>,
) -> (f32, f32) {
    let margin_w = if position.mode == PositionMode::Fixed {
        let left = match position.horizontal {
            HorizontalAnchor::Left => finite_or(position.margin.left, 0.0).max(0.0),
            HorizontalAnchor::Right | HorizontalAnchor::Center => 0.0,
        };
        let right = match position.horizontal {
            HorizontalAnchor::Right => finite_or(position.margin.right, 0.0).max(0.0),
            HorizontalAnchor::Left | HorizontalAnchor::Center => 0.0,
        };
        left + right
    } else {
        24.0
    };
    let margin_h = if position.mode == PositionMode::Fixed {
        let top = match position.vertical {
            VerticalAnchor::Top => finite_or(position.margin.top, 0.0).max(0.0),
            VerticalAnchor::Bottom | VerticalAnchor::Center => 0.0,
        };
        let bottom = match position.vertical {
            VerticalAnchor::Bottom => finite_or(position.margin.bottom, 0.0).max(0.0),
            VerticalAnchor::Top | VerticalAnchor::Center => 0.0,
        };
        top + bottom
    } else {
        48.0
    };

    let (disp_max_w, disp_max_h) = match display_size {
        Some((dw, dh)) if dw.is_finite() && dh.is_finite() => {
            ((dw - margin_w).max(220.0), (dh - margin_h).max(120.0))
        }
        _ => (f32::INFINITY, f32::INFINITY),
    };

    if sizing.mode == SizingMode::Fixed {
        return (disp_max_w, disp_max_h);
    }

    let cfg_max_w = sizing
        .max_width
        .filter(|v| v.is_finite())
        .unwrap_or(f32::INFINITY);
    let cfg_max_h = sizing
        .max_height
        .filter(|v| v.is_finite())
        .unwrap_or(f32::INFINITY);

    (cfg_max_w.min(disp_max_w), cfg_max_h.min(disp_max_h))
}
