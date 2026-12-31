#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stdout,
    clippy::print_stderr
)]

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gpui::{
    App, AppContext, Bounds, Size, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions,
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    point, px,
};

use aiud::app::{InstanceAcquire, InstanceScope, acquire_or_toggle, clamped_initial_window_size};
use aiud::config::{
    HorizontalAnchor, LayoutDirection, PositionConfig, PositionMode, ThemeMode, ThemePreference,
    VerticalAnchor, load_config, resolve_colors_path, resolve_secrets_path,
};
use aiud::providers::terminate_active_children;
use aiud::ui::DashboardView;
use aiud::ui::theme::DashboardTheme;

enum CliAction {
    Run(CliArgs),
    ExitSuccess,
}

struct CliArgs {
    config_path: Option<PathBuf>,
    mock: bool,
    mock_delay_ms: Option<u64>,
    scroll_bottom: bool,
    theme_override: Option<ThemePreference>,
    layout_override: Option<LayoutDirection>,
    hide_close_button: bool,
    fixed_size: Option<(f32, f32)>,
}

fn next_flag_value_os(
    args: &mut impl Iterator<Item = OsString>,
    flag: &str,
) -> Result<OsString, String> {
    args.next()
        .ok_or_else(|| format!("Missing value for flag '{flag}'"))
}

fn next_flag_value(
    args: &mut impl Iterator<Item = OsString>,
    flag: &str,
) -> Result<String, String> {
    next_flag_value_os(args, flag)?
        .into_string()
        .map_err(|_| format!("Invalid UTF-8 value for flag '{flag}'"))
}

fn write_help_or_version(text: &str) {
    let _ = std::io::stdout().write_all(text.as_bytes());
}

fn parse_args() -> Result<CliAction, String> {
    let mut args = std::env::args_os().skip(1);
    let mut out = CliArgs {
        config_path: None,
        mock: false,
        mock_delay_ms: None,
        scroll_bottom: false,
        theme_override: None,
        layout_override: None,
        hide_close_button: false,
        fixed_size: None,
    };

    while let Some(arg_os) = args.next() {
        let arg = arg_os
            .to_str()
            .ok_or_else(|| format!("Unknown CLI argument '{}'", arg_os.to_string_lossy()))?;
        match arg {
            "-h" | "--help" => {
                write_help_or_version(
                    "AI Usage Dashboard (aiud)\n\
                     Usage: aiud [OPTIONS]\n\
                     Options:\n\
                       --config <PATH>           Path to config JSON\n\
                       --theme <light|dark|dynamic>\n\
                       --layout <horizontal|vertical>\n\
                       --fixed-size <WxH>        Override sizing with fixed dimensions (>= 220x120)\n\
                       --hide-close-button       Hide close button in top bar\n\
                       --mock                    Render deterministic mock providers\n\
                       --mock-delay-ms <MS>      Implies --mock with simulated load delay\n\
                       --scroll-bottom           Scroll to end after initial load\n\
                       -V, --version             Print version\n\
                       -h, --help                Print help\n",
                );
                return Ok(CliAction::ExitSuccess);
            }
            "-V" | "--version" => {
                write_help_or_version(&format!("aiud {}\n", env!("CARGO_PKG_VERSION")));
                return Ok(CliAction::ExitSuccess);
            }
            "--config" => {
                let p = next_flag_value_os(&mut args, "--config")?;
                out.config_path = Some(PathBuf::from(p));
            }
            "--mock" => out.mock = true,
            "--mock-delay-ms" => {
                let raw = next_flag_value(&mut args, "--mock-delay-ms")?;
                let ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid --mock-delay-ms value '{raw}'"))?;
                out.mock = true;
                out.mock_delay_ms = Some(ms);
            }
            "--scroll-bottom" => out.scroll_bottom = true,
            "--theme" => {
                let t = next_flag_value(&mut args, "--theme")?;
                out.theme_override = Some(match t.as_str() {
                    "light" => ThemePreference::Light,
                    "dark" => ThemePreference::Dark,
                    "dynamic" => ThemePreference::Dynamic,
                    _ => {
                        return Err(format!(
                            "Invalid --theme '{t}' (expected light|dark|dynamic)"
                        ));
                    }
                });
            }
            "--layout" => {
                let l = next_flag_value(&mut args, "--layout")?;
                out.layout_override = Some(match l.as_str() {
                    "horizontal" => LayoutDirection::Horizontal,
                    "vertical" => LayoutDirection::Vertical,
                    _ => {
                        return Err(format!(
                            "Invalid --layout '{l}' (expected horizontal|vertical)"
                        ));
                    }
                });
            }
            "--hide-close-button" => out.hide_close_button = true,
            "--fixed-size" => {
                let spec = next_flag_value(&mut args, "--fixed-size")?;
                let (w, h) = spec
                    .split_once('x')
                    .ok_or_else(|| format!("Invalid --fixed-size '{spec}' (expected WxH)"))?;
                let (wf, hf) = (
                    w.parse::<f32>()
                        .map_err(|_| format!("Invalid width in --fixed-size '{spec}'"))?,
                    h.parse::<f32>()
                        .map_err(|_| format!("Invalid height in --fixed-size '{spec}'"))?,
                );
                if !wf.is_finite() || !hf.is_finite() || wf < 220.0 || hf < 120.0 {
                    return Err(format!(
                        "Invalid --fixed-size '{spec}' (minimum finite dimensions are 220x120)"
                    ));
                }
                out.fixed_size = Some((wf, hf));
            }
            other => return Err(format!("Unknown CLI argument '{other}'")),
        }
    }
    Ok(CliAction::Run(out))
}

fn build_layer_shell_options(pos: &PositionConfig) -> LayerShellOptions {
    let mut anchor = Anchor::empty();
    match pos.vertical {
        VerticalAnchor::Top => anchor |= Anchor::TOP,
        VerticalAnchor::Bottom => anchor |= Anchor::BOTTOM,
        VerticalAnchor::Center => {}
    }
    match pos.horizontal {
        HorizontalAnchor::Left => anchor |= Anchor::LEFT,
        HorizontalAnchor::Right => anchor |= Anchor::RIGHT,
        HorizontalAnchor::Center => {}
    }

    LayerShellOptions {
        namespace: "aiud".to_string(),
        layer: Layer::Top,
        anchor,
        exclusive_zone: None,
        exclusive_edge: None,
        margin: Some((
            px(pos.margin.top),
            px(pos.margin.right),
            px(pos.margin.bottom),
            px(pos.margin.left),
        )),
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
    }
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,aiud=info")),
        )
        .init();

    let cli = match parse_args() {
        Ok(CliAction::Run(parsed)) => parsed,
        Ok(CliAction::ExitSuccess) => return ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = %err, "Failed to parse CLI arguments");
            let _ = writeln!(std::io::stderr(), "Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut config = match load_config(cli.config_path.as_deref()) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!(error = %err, "Failed to load configuration");
            return ExitCode::FAILURE;
        }
    };

    let scope = match InstanceScope::from_runtime(cli.config_path.as_deref(), cli.mock) {
        Ok(s) => s,
        Err(err) => {
            tracing::error!(error = %err, "Failed to resolve single-instance scope");
            let _ = writeln!(std::io::stderr(), "Error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let instance_mutex = match acquire_or_toggle(&scope) {
        Ok(InstanceAcquire::Primary(mutex)) => mutex,
        Ok(InstanceAcquire::ToggledExisting) => return ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = %err, "Failed to coordinate single-instance mutex");
            let _ = writeln!(std::io::stderr(), "Error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let (toggle_signal, ipc_handle) = match instance_mutex.spawn_toggle_listener() {
        Ok(pair) => pair,
        Err(err) => {
            tracing::error!(error = %err, "Failed to start single-instance IPC listener");
            let _ = writeln!(std::io::stderr(), "Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(theme) = cli.theme_override {
        config.window.theme = theme;
    }
    if let Some(layout) = cli.layout_override {
        config.window.layout = layout;
    }
    if cli.hide_close_button {
        config.window.hide_close_button = true;
    }
    if let Some((w, h)) = cli.fixed_size {
        config.window.sizing.mode = aiud::config::SizingMode::Fixed;
        config.window.sizing.width = w;
        config.window.sizing.height = h;
    }

    let colors_path = resolve_colors_path(cli.config_path.as_deref());
    let secrets_path = resolve_secrets_path(cli.config_path.as_deref());
    let initial_theme = match DashboardTheme::from_config(
        config.window.theme,
        colors_path.as_deref(),
        config.window.transparent,
        config.window.opacity,
    ) {
        Ok(theme) => theme,
        Err(err) => {
            tracing::warn!(
                error = %err,
                colors_path = ?colors_path,
                "Failed to load dynamic theme colors at startup; falling back to dark until colors.json updates"
            );
            DashboardTheme::from_mode(
                ThemeMode::Dark,
                config.window.transparent,
                config.window.opacity,
            )
        }
    };

    let mock_mode = cli.mock;
    let mock_delay_ms = cli.mock_delay_ms;
    let scroll_bottom = cli.scroll_bottom;
    let exit_code = Rc::new(Cell::new(ExitCode::SUCCESS));
    let exit_code_for_app = Rc::clone(&exit_code);
    let toggle_signal_for_app = Rc::new(RefCell::new(Some(toggle_signal)));

    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        if let Some(signal) = toggle_signal_for_app.borrow_mut().take() {
            cx.spawn(async move |cx| {
                signal.notified().await;
                cx.update(|cx| {
                    for handle in cx.windows() {
                        let _ = handle.update(cx, |_, window, _| {
                            window.remove_window();
                        });
                    }
                    cx.quit();
                });
            })
            .detach();
        }

        let display_bounds = cx
            .primary_display()
            .or_else(|| cx.displays().into_iter().next())
            .map(|d| {
                let b = d.bounds();
                (f32::from(b.size.width), f32::from(b.size.height))
            })
            .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0);

        let init_dims = clamped_initial_window_size(
            &config.window.sizing,
            &config.window.position,
            display_bounds,
        );
        let window_bounds = Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: Size::new(px(init_dims.width), px(init_dims.height)),
        }));

        let window_background = if config.window.transparent {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        };

        let kind = match config.window.position.mode {
            PositionMode::Fixed => {
                WindowKind::LayerShell(build_layer_shell_options(&config.window.position))
            }
            PositionMode::Floating => WindowKind::Normal,
        };

        let options = WindowOptions {
            window_bounds,
            titlebar: None,
            focus: true,
            show: true,
            kind,
            is_movable: config.window.position.mode == PositionMode::Floating,
            is_resizable: false,
            is_minimizable: false,
            window_background,
            app_id: Some("aiud".to_string()),
            ..Default::default()
        };

        let cfg = config.clone();
        let colors_path_for_view = colors_path.clone();
        let secrets_path_for_view = secrets_path.clone();
        let open_task = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                DashboardView::new(
                    cfg,
                    initial_theme,
                    colors_path_for_view,
                    secrets_path_for_view.as_deref(),
                    mock_mode,
                    mock_delay_ms,
                    scroll_bottom,
                    display_bounds,
                    window,
                    cx,
                )
            })
        });
        let exit_code_spawn = Rc::clone(&exit_code_for_app);
        cx.spawn(async move |cx| {
            if let Err(err) = open_task.await {
                tracing::error!(error = %err, "Failed to open AI Usage Dashboard window");
                exit_code_spawn.set(ExitCode::FAILURE);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });

    ipc_handle.shutdown_and_join();
    terminate_active_children();

    exit_code.get()
}
