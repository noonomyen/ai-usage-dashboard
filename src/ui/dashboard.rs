use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Point, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    div, px, size,
};
use jiff::Timestamp;

use crate::app::{ProviderSlot, ToggleSignal, clamp_measured_window_size, execute_fetch_sync};
use crate::config::{
    AppConfig, LayoutDirection, PositionMode, SizingMode, ThemeMode, ThemePreference,
};
use crate::domain::{FetchStatus, ProviderState};
use crate::providers::mock::mock_all_states;
use crate::ui::assets::{IconCache, load_custom_icon};
use crate::ui::components::{
    CardRenderStyle, SmoothScrollState, render_provider_card, render_top_bar,
};
use crate::ui::theme::{DashboardTheme, read_colors_stamp};

const REVEAL_DURATION_SECS: f32 = 0.18;
const THEME_WATCH_INTERVAL: Duration = Duration::from_millis(250);

pub struct DashboardView {
    config: AppConfig,
    colors_path: Option<PathBuf>,
    theme: DashboardTheme,
    focus_handle: FocusHandle,
    slots: Vec<ProviderSlot>,
    providers: Vec<ProviderState>,
    reveal_started_at: Vec<Option<Instant>>,
    reveal_progress: Vec<f32>,
    icons: IconCache,
    scroll: SmoothScrollState,
    mock_mode: bool,
    mock_delay_ms: Option<u64>,
    mock_generations: Vec<u64>,
    mock_loading_slots: Vec<bool>,
    pending_scroll_bottom: Rc<Cell<bool>>,
    needs_scroll_sync: Rc<Cell<bool>>,
    active_display_bounds: Rc<Cell<Option<(f32, f32)>>>,
    last_resized_target: Rc<Cell<Option<(f32, f32)>>>,
    theme_generation: Rc<Cell<u64>>,
    _theme_watch_task: Option<Task<()>>,
}

impl DashboardView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: AppConfig,
        initial_theme: DashboardTheme,
        colors_path: Option<PathBuf>,
        secrets_path: Option<&Path>,
        mock_mode: bool,
        mock_delay_ms: Option<u64>,
        scroll_bottom: bool,
        display_bounds: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let (slots, providers, reveal_started_at, reveal_progress) = if mock_mode {
            let final_mock = mock_all_states(Timestamp::now());
            let count = final_mock.len();
            if mock_delay_ms.is_some() {
                let loading_states = final_mock
                    .iter()
                    .map(|p| ProviderState {
                        index: p.index,
                        kind: p.kind,
                        display_title: p.display_title.clone(),
                        custom_icon_path: p.custom_icon_path.clone(),
                        status: FetchStatus::Loading,
                        refreshing: false,
                    })
                    .collect();
                (
                    Vec::new(),
                    loading_states,
                    vec![None; count],
                    vec![0.0; count],
                )
            } else {
                (Vec::new(), final_mock, vec![None; count], vec![1.0; count])
            }
        } else {
            let enabled: Vec<_> = config
                .providers
                .iter()
                .filter(|p| p.is_enabled())
                .cloned()
                .collect();
            let slots: Vec<ProviderSlot> = enabled
                .into_iter()
                .map(|cfg| ProviderSlot::from_config_with_secrets(cfg, secrets_path))
                .collect();
            let states: Vec<ProviderState> = slots
                .iter()
                .enumerate()
                .map(|(i, s)| s.initial_state(i))
                .collect();
            let count = states.len();
            (slots, states, vec![None; count], vec![0.0; count])
        };

        let count = providers.len();
        let initial_mock_loading = mock_mode && mock_delay_ms.is_some();
        let initial_display = current_display_bounds(window, cx).or(display_bounds);
        let mut view = Self {
            config,
            colors_path,
            theme: initial_theme,
            focus_handle,
            slots,
            providers,
            reveal_started_at,
            reveal_progress,
            icons: IconCache::default(),
            scroll: SmoothScrollState::new(),
            mock_mode,
            mock_delay_ms,
            mock_generations: vec![0; count],
            mock_loading_slots: vec![initial_mock_loading; count],
            pending_scroll_bottom: Rc::new(Cell::new(scroll_bottom)),
            needs_scroll_sync: Rc::new(Cell::new(false)),
            active_display_bounds: Rc::new(Cell::new(initial_display)),
            last_resized_target: Rc::new(Cell::new(None)),
            theme_generation: Rc::new(Cell::new(0)),
            _theme_watch_task: None,
        };

        cx.observe_window_bounds(window, |view, window, cx| {
            let active = current_display_bounds(window, cx);
            if active.is_some() && active != view.active_display_bounds.get() {
                view.active_display_bounds.set(active);
                view.last_resized_target.set(None);
                cx.notify();
            }
        })
        .detach();

        if view.config.window.theme == ThemePreference::Dynamic
            && let Some(colors_path) = view.colors_path.clone()
        {
            view.spawn_theme_watcher(colors_path, window, cx);
        }

        view.ensure_custom_icons_loaded(window, cx);

        if mock_mode {
            if let Some(delay_ms) = mock_delay_ms {
                view.spawn_delayed_mock_load(delay_ms, None, window, cx);
            }
        } else {
            view.refresh_all(window, cx);
        }

        view
    }

    fn ensure_custom_icons_loaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut to_load: Vec<String> = Vec::new();
        for p in &self.providers {
            if let Some(path) = p.custom_icon_path.as_deref()
                && self.icons.needs_custom_load(path)
            {
                self.icons.mark_custom_pending(path);
                to_load.push(path.to_string());
            }
        }
        if to_load.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    to_load
                        .into_iter()
                        .map(|path| {
                            let img = load_custom_icon(Path::new(&path));
                            (path, img)
                        })
                        .collect::<Vec<_>>()
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                for (path, img) in loaded {
                    view.icons.insert_custom(&path, img);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spawn_theme_watcher(
        &mut self,
        colors_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let transparent = self.config.window.transparent;
        let opacity = self.config.window.opacity;
        let theme_gen = Rc::clone(&self.theme_generation);
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut last_stamp = read_colors_stamp(&colors_path);
            let mut retry_pending = false;

            loop {
                cx.background_executor().timer(THEME_WATCH_INTERVAL).await;

                let path_clone = colors_path.clone();
                let current_stamp = last_stamp;
                let observed_gen = theme_gen.get();
                let checked = cx
                    .background_executor()
                    .spawn(async move {
                        let stamp = read_colors_stamp(&path_clone);
                        if stamp == current_stamp {
                            return (stamp, None, false);
                        }
                        let loaded = if stamp.is_some() {
                            match DashboardTheme::from_colors_file(
                                &path_clone,
                                transparent,
                                opacity,
                            ) {
                                Ok(theme) => Some(theme),
                                Err(err) => {
                                    tracing::warn!(
                                        path = %path_clone.display(),
                                        error = %err,
                                        "Failed to reload dynamic colors.json"
                                    );
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        (stamp, loaded, true)
                    })
                    .await;

                let (stamp, loaded, changed) = checked;
                if !changed {
                    continue;
                }

                match (stamp, loaded) {
                    (Some(s), Some(new_theme)) => {
                        if theme_gen.get() != observed_gen {
                            continue;
                        }
                        last_stamp = Some(s);
                        retry_pending = false;
                        let next_gen = observed_gen.wrapping_add(1);
                        theme_gen.set(next_gen);
                        let res = this.update(cx, |view, cx| {
                            if view.theme != new_theme {
                                view.theme = new_theme;
                                cx.notify();
                            }
                        });
                        if res.is_err() {
                            break;
                        }
                    }
                    (Some(s), None) => {
                        if retry_pending {
                            last_stamp = Some(s);
                            retry_pending = false;
                        } else {
                            retry_pending = true;
                        }
                    }
                    (None, _) => {
                        if theme_gen.get() != observed_gen {
                            continue;
                        }
                        last_stamp = None;
                        retry_pending = false;
                        let next_gen = observed_gen.wrapping_add(1);
                        theme_gen.set(next_gen);
                        let fallback =
                            DashboardTheme::from_mode(ThemeMode::Dark, transparent, opacity);
                        let res = this.update(cx, |view, cx| {
                            if view.theme != fallback {
                                view.theme = fallback;
                                cx.notify();
                            }
                        });
                        if res.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        self._theme_watch_task = Some(task);
    }

    fn spawn_delayed_mock_load(
        &mut self,
        delay_ms: u64,
        only_index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut expected_gens: Vec<(usize, u64)> = Vec::new();
        for idx in 0..self.providers.len() {
            if let Some(target_idx) = only_index
                && idx != target_idx
            {
                continue;
            }
            if only_index.is_some() && self.mock_loading_slots.get(idx).copied() == Some(true) {
                continue;
            }
            if let Some(slot_gen) = self.mock_generations.get_mut(idx) {
                *slot_gen = slot_gen.wrapping_add(1);
                expected_gens.push((idx, *slot_gen));
            }
            if let Some(flag) = self.mock_loading_slots.get_mut(idx) {
                *flag = true;
            }
        }
        if expected_gens.is_empty() {
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms))
                .await;
            let loaded = cx
                .background_executor()
                .spawn(async move { mock_all_states(Timestamp::now()) })
                .await;

            let _ = this.update(cx, |view, cx| {
                let mut any_updated = false;
                for (idx, item) in loaded.into_iter().enumerate() {
                    let Some(&(_, gen_id)) = expected_gens.iter().find(|&&(i, _)| i == idx) else {
                        continue;
                    };
                    if view.mock_generations.get(idx).copied() != Some(gen_id) {
                        continue;
                    }
                    any_updated = true;
                    if let Some(flag) = view.mock_loading_slots.get_mut(idx) {
                        *flag = false;
                    }
                    let becomes_ready = matches!(item.status, FetchStatus::Ready(_));
                    let was_ready = view
                        .providers
                        .get(idx)
                        .is_some_and(|p| matches!(p.status, FetchStatus::Ready(_)));
                    if let Some(target) = view.providers.get_mut(idx) {
                        target.status = item.status;
                        target.refreshing = false;
                    }
                    if becomes_ready && !was_ready {
                        if let Some(started) = view.reveal_started_at.get_mut(idx) {
                            *started = Some(Instant::now());
                        }
                        if let Some(progress) = view.reveal_progress.get_mut(idx) {
                            *progress = 0.02;
                        }
                    } else if becomes_ready
                        && let Some(progress) = view.reveal_progress.get_mut(idx)
                    {
                        *progress = 1.0;
                    }
                }
                if any_updated {
                    view.last_resized_target.set(None);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn spawn_theme_reload(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(colors_path) = self.colors_path.clone() else {
            return;
        };
        let pref = self.config.window.theme;
        let transparent = self.config.window.transparent;
        let opacity = self.config.window.opacity;
        let next_gen = self.theme_generation.get().wrapping_add(1);
        self.theme_generation.set(next_gen);
        let theme_gen = Rc::clone(&self.theme_generation);
        let colors_path_for_log = colors_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let reloaded = cx
                .background_executor()
                .spawn(async move {
                    DashboardTheme::from_config(pref, Some(&colors_path), transparent, opacity)
                })
                .await;

            match reloaded {
                Ok(new_theme) => {
                    if theme_gen.get() != next_gen {
                        return;
                    }
                    let _ = this.update(cx, |view, cx| {
                        if view.theme != new_theme {
                            view.theme = new_theme;
                            cx.notify();
                        }
                    });
                }
                Err(err) => {
                    tracing::warn!(
                        path = %colors_path_for_log.display(),
                        error = %err,
                        "Failed to refresh dynamic theme"
                    );
                }
            }
        })
        .detach();
    }

    pub fn refresh_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.config.window.theme == ThemePreference::Dynamic {
            self.spawn_theme_reload(window, cx);
        }
        self.icons.clear_failed_custom();
        self.ensure_custom_icons_loaded(window, cx);
        if self.mock_mode {
            if let Some(delay_ms) = self.mock_delay_ms {
                let mut reset_layout = false;
                for p in &mut self.providers {
                    if matches!(p.status, FetchStatus::Ready(_)) {
                        p.refreshing = true;
                    } else {
                        p.status = FetchStatus::Loading;
                        p.refreshing = false;
                        reset_layout = true;
                    }
                }
                if reset_layout {
                    self.scroll.clamp_to_bounds();
                    self.last_resized_target.set(None);
                }
                self.spawn_delayed_mock_load(delay_ms, None, window, cx);
                cx.notify();
            }
            return;
        }
        for idx in 0..self.slots.len() {
            self.refresh_one(idx, window, cx);
        }
    }

    pub fn refresh_one(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(icon_path) = self
            .providers
            .get(index)
            .and_then(|p| p.custom_icon_path.clone())
        {
            self.icons.clear_failed_custom_for(&icon_path);
            self.ensure_custom_icons_loaded(window, cx);
        }
        if self.mock_mode {
            if let Some(delay_ms) = self.mock_delay_ms
                && self.mock_loading_slots.get(index).copied() != Some(true)
                && let Some(p) = self.providers.get_mut(index)
            {
                if matches!(p.status, FetchStatus::Ready(_)) {
                    p.refreshing = true;
                } else {
                    p.status = FetchStatus::Loading;
                    self.scroll.clamp_to_bounds();
                    self.last_resized_target.set(None);
                }
                cx.notify();
                self.spawn_delayed_mock_load(delay_ms, Some(index), window, cx);
            }
            return;
        }
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        let Some(in_flight_guard) = slot.try_acquire_in_flight() else {
            return;
        };

        let gen_id = slot.next_generation();
        let fetcher = Arc::clone(&slot.fetcher);
        let label = slot.config.display_title();
        let timeout = slot.config.timeout();

        let keep_existing_layout = if let Some(provider) = self.providers.get_mut(index) {
            if matches!(provider.status, FetchStatus::Ready(_)) {
                provider.refreshing = true;
                true
            } else {
                provider.status = FetchStatus::Loading;
                provider.refreshing = false;
                if let Some(started) = self.reveal_started_at.get_mut(index) {
                    *started = None;
                }
                if let Some(progress) = self.reveal_progress.get_mut(index) {
                    *progress = 0.0;
                }
                false
            }
        } else {
            false
        };
        if !keep_existing_layout {
            self.scroll.clamp_to_bounds();
            self.last_resized_target.set(None);
        }
        cx.notify();

        let wake = ToggleSignal::default();
        let wake_bg = wake.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let spawn_res = std::thread::Builder::new()
            .name("aiud-fetch".into())
            .spawn(move || {
                struct WakeOnDrop(ToggleSignal);
                impl Drop for WakeOnDrop {
                    fn drop(&mut self) {
                        self.0.trigger();
                    }
                }
                let _wake = WakeOnDrop(wake_bg);
                let guard = in_flight_guard;
                let status = execute_fetch_sync(&*fetcher, &label, timeout);
                let _ = tx.send((status, guard));
            });
        if let Err(err) = spawn_res {
            tracing::error!(error = %err, "Failed to spawn provider fetch thread");
            if let Some(provider) = self.providers.get_mut(index) {
                provider.refreshing = false;
                if !matches!(provider.status, FetchStatus::Ready(_)) {
                    provider.status = FetchStatus::Error {
                        hint: "Failed to start fetch".to_string(),
                    };
                }
            }
            cx.notify();
            return;
        }

        cx.spawn_in(window, async move |this, cx| {
            wake.notified().await;
            let received = rx.try_recv().ok();

            let Some((status, guard)) = received else {
                let _ = this.update(cx, |view, cx| {
                    let is_current = view
                        .slots
                        .get(index)
                        .is_some_and(|s| s.is_current_generation(gen_id));
                    if !is_current {
                        return;
                    }
                    if let Some(provider) = view.providers.get_mut(index) {
                        provider.refreshing = false;
                        if !matches!(provider.status, FetchStatus::Ready(_)) {
                            provider.status = FetchStatus::Error {
                                hint: "Provider worker failed".to_string(),
                            };
                        }
                    }
                    view.last_resized_target.set(None);
                    cx.notify();
                });
                return;
            };
            let _guard = guard;
            let _ = this.update(cx, |view, cx| {
                let is_current = view
                    .slots
                    .get(index)
                    .is_some_and(|s| s.is_current_generation(gen_id));
                if !is_current {
                    return;
                }
                let was_ready = view
                    .providers
                    .get(index)
                    .is_some_and(|p| matches!(p.status, FetchStatus::Ready(_)));
                if let Some(provider) = view.providers.get_mut(index) {
                    provider.status = status;
                    provider.refreshing = false;
                }
                drop(_guard);
                view.last_resized_target.set(None);
                if !was_ready {
                    if let Some(started) = view.reveal_started_at.get_mut(index) {
                        *started = Some(Instant::now());
                    }
                    if let Some(progress) = view.reveal_progress.get_mut(index) {
                        *progress = 0.02;
                    }
                } else if let Some(progress) = view.reveal_progress.get_mut(index) {
                    *progress = 1.0;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn loads_settled(&self) -> bool {
        if self.mock_mode {
            !self.mock_loading_slots.iter().any(|&v| v)
        } else {
            !self
                .slots
                .iter()
                .any(|s| s.in_flight.load(Ordering::SeqCst))
        }
    }

    fn step_animations(&mut self, window: &mut Window) {
        let mut any_animating = false;
        let now = Instant::now();

        for (started_slot, progress_slot) in self
            .reveal_started_at
            .iter_mut()
            .zip(self.reveal_progress.iter_mut())
        {
            if let Some(started) = *started_slot {
                let t = (now.duration_since(started).as_secs_f32() / REVEAL_DURATION_SECS)
                    .clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                *progress_slot = eased;
                if t >= 1.0 {
                    *started_slot = None;
                } else {
                    any_animating = true;
                }
            }
        }

        if self.needs_scroll_sync.replace(false) {
            self.scroll.sync_from_handle();
        }
        self.scroll.step_animation(window);
        if any_animating {
            window.request_animation_frame();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "f5" => {
                self.refresh_all(window, cx);
            }
            "escape" | "q" => {
                cx.quit();
            }
            _ => {}
        }
    }
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step_animations(window);
        self.scroll.clamp_to_bounds();

        let now = Timestamp::now();
        let theme = self.theme;
        let direction = self.config.bar_direction;
        let layout = self.config.window.layout;
        let hide_close_button = self.config.window.hide_close_button;
        let is_movable = self.config.window.position.mode == PositionMode::Floating;

        let mut root_base = div();

        let is_dynamic = self.config.window.sizing.mode == SizingMode::Dynamic;
        let settled = self.loads_settled();
        if is_dynamic || self.pending_scroll_bottom.get() {
            let scroll_handle = self.scroll.handle.clone();
            let item_count = self.providers.len();
            let sizing = self.config.window.sizing;
            let position = self.config.window.position;
            let display_cell = Rc::clone(&self.active_display_bounds);
            let last_resized = Rc::clone(&self.last_resized_target);
            let pending_scroll = Rc::clone(&self.pending_scroll_bottom);
            let needs_sync = Rc::clone(&self.needs_scroll_sync);

            root_base = root_base.on_children_prepainted(move |children_bounds, window, _cx| {
                if is_dynamic
                    && let Some(top_bar_bounds) = children_bounds.first()
                    && let Some(list_bounds) = children_bounds.get(1)
                {
                    let chrome_w = (f32::from(top_bar_bounds.origin.x) * 2.0).max(0.0);
                    let chrome_h = (f32::from(list_bounds.origin.y)
                        + f32::from(top_bar_bounds.origin.y))
                    .max(0.0);

                    let mut min_x = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut min_y = f32::INFINITY;
                    let mut max_y = f32::NEG_INFINITY;
                    let mut any_bounds = false;

                    for idx in 0..item_count.max(1) {
                        if let Some(b) = scroll_handle.bounds_for_item(idx) {
                            let x0 = f32::from(b.origin.x);
                            let y0 = f32::from(b.origin.y);
                            let x1 = x0 + f32::from(b.size.width);
                            let y1 = y0 + f32::from(b.size.height);
                            min_x = min_x.min(x0);
                            max_x = max_x.max(x1);
                            min_y = min_y.min(y0);
                            max_y = max_y.max(y1);
                            any_bounds = true;
                        }
                    }

                    if any_bounds {
                        let content_w = (max_x - min_x).max(0.0);
                        let content_h = (max_y - min_y).max(0.0);
                        let target = clamp_measured_window_size(
                            layout,
                            &sizing,
                            &position,
                            display_cell.get(),
                            chrome_w,
                            chrome_h,
                            content_w,
                            content_h,
                        );

                        let target_pair = (target.width, target.height);
                        if last_resized.get() != Some(target_pair) {
                            last_resized.set(Some(target_pair));
                            let cur = window.bounds().size;
                            if (f32::from(cur.width) - target.width).abs() > 0.5
                                || (f32::from(cur.height) - target.height).abs() > 0.5
                            {
                                window.resize(size(px(target.width), px(target.height)));
                                return;
                            }
                        }
                    }
                }

                if settled && pending_scroll.get() {
                    let max_off = scroll_handle.max_offset();
                    let ox = f32::from(max_off.x).max(0.0);
                    let oy = f32::from(max_off.y).max(0.0);
                    if ox > 0.0 || oy > 0.0 {
                        scroll_handle.set_offset(Point::new(px(-ox), px(-oy)));
                        needs_sync.set(true);
                    } else if item_count > 0 {
                        scroll_handle.scroll_to_item(item_count - 1);
                        needs_sync.set(true);
                    }
                    pending_scroll.set(false);
                    window.request_animation_frame();
                }
            });
        }

        let entity_close = cx.entity().clone();
        let root = root_base
            .id("aiud-root")
            .font_family("Noto Sans")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _ev, window, cx| {
                    this.refresh_all(window, cx);
                }),
            )
            .size_full()
            .p(px(14.))
            .rounded(px(18.))
            .bg(theme.window_bg)
            .border_1()
            .border_color(theme.outline_variant)
            .flex()
            .flex_col()
            .gap(px(10.))
            .overflow_hidden()
            .child(render_top_bar(
                &theme,
                hide_close_button,
                is_movable,
                move |_window, cx| {
                    entity_close.update(cx, |_this, cx| {
                        cx.quit();
                    });
                },
            ));

        let card_width = match layout {
            LayoutDirection::Vertical => None,
            LayoutDirection::Horizontal => Some(self.config.window.sizing.horizontal_card_width()),
        };

        let mut list = div()
            .id("provider-scroll-list")
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .min_w(px(0.));

        list = match layout {
            LayoutDirection::Vertical => list.overflow_y_scroll().flex().flex_col().gap(px(10.)),
            LayoutDirection::Horizontal => list
                .overflow_scroll()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.)),
        };

        list = list
            .track_scroll(&self.scroll.handle)
            .on_scroll(cx.listener(move |this, ev, _window, cx| {
                this.pending_scroll_bottom.set(false);
                if this.scroll.on_scroll_wheel(ev, layout) {
                    cx.notify();
                }
                cx.stop_propagation();
            }));

        if self.providers.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(14.))
                    .bg(theme.surface_container)
                    .text_xs()
                    .text_color(theme.on_surface_variant)
                    .child(SharedString::from("No providers enabled")),
            );
        } else {
            for (idx, p) in self.providers.iter().enumerate() {
                let icon = self.icons.get_for_provider(
                    p.kind,
                    theme.mode,
                    Some(theme.on_surface),
                    p.custom_icon_path.as_deref(),
                );
                let reveal = self.reveal_progress.get(idx).copied().unwrap_or(1.0);
                let entity = cx.entity().clone();
                let card_style = CardRenderStyle {
                    card_width,
                    now,
                    direction,
                    reveal,
                    theme: &theme,
                };
                list = list.child(render_provider_card(
                    p,
                    icon,
                    &card_style,
                    move |window, cx| {
                        entity.update(cx, |this, cx| {
                            this.refresh_one(idx, window, cx);
                        });
                    },
                ));
            }
        }

        root.child(list)
    }
}

fn current_display_bounds(window: &Window, cx: &App) -> Option<(f32, f32)> {
    let display = window
        .display(cx)
        .or_else(|| cx.primary_display())
        .or_else(|| cx.displays().into_iter().next())?;
    let b = display.bounds();
    let w = f32::from(b.size.width);
    let h = f32::from(b.size.height);
    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        Some((w, h))
    } else {
        None
    }
}
