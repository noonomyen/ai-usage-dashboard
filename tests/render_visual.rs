use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct LayerEntry {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    namespace: String,
    pid: u32,
}

fn find_aiud_layer_bounds(pid: u32) -> Option<(i32, i32, i32, i32)> {
    let output = Command::new("hyprctl")
        .args(["layers", "-j"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let root: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let obj = root.as_object()?;
    for monitor in obj.values() {
        let Some(levels) = monitor.get("levels").and_then(|v| v.as_object()) else {
            continue;
        };
        for layer_list in levels.values() {
            let Ok(entries) = serde_json::from_value::<Vec<LayerEntry>>(layer_list.clone()) else {
                continue;
            };
            for entry in entries {
                if entry.namespace == "aiud" && entry.pid == pid && entry.w > 0 && entry.h > 0 {
                    return Some((entry.x, entry.y, entry.w, entry.h));
                }
            }
        }
    }
    None
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_and_wait_bounds(bin: &Path, args: &[&str]) -> (ChildGuard, (i32, i32, i32, i32)) {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    let nvidia_icd = Path::new("/usr/share/vulkan/icd.d/nvidia_icd.json");
    if nvidia_icd.exists() {
        cmd.env("VK_ICD_FILENAMES", nvidia_icd);
    }

    let child = cmd.spawn().expect("failed to spawn aiud for render test");
    let pid = child.id();
    let mut guard = ChildGuard(child);

    let deadline = Instant::now() + Duration::from_secs(10);
    let bounds = loop {
        if let Some(b) = find_aiud_layer_bounds(pid) {
            break b;
        }
        if let Ok(Some(status)) = guard.0.try_wait() {
            panic!("aiud exited early with status {status} before opening LayerShell window");
        }
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for aiud LayerShell window"
        );
        thread::sleep(Duration::from_millis(30));
    };

    (guard, bounds)
}

struct TempVisualGuard {
    cfg_dir: PathBuf,
    screenshots_dir: PathBuf,
}

impl Drop for TempVisualGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.cfg_dir);
        eprintln!("Screenshots saved to: {}", self.screenshots_dir.display());
    }
}

fn wait_for_layer_bounds_match<F>(
    guard: &mut ChildGuard,
    fallback: (i32, i32, i32, i32),
    timeout: Duration,
    mut pred: F,
) -> (i32, i32, i32, i32)
where
    F: FnMut((i32, i32, i32, i32)) -> bool,
{
    let pid = guard.0.id();
    let deadline = Instant::now() + timeout;
    let mut latest = fallback;
    while Instant::now() < deadline {
        if let Some(b) = find_aiud_layer_bounds(pid) {
            latest = b;
            if pred(b) {
                return b;
            }
        }
        if let Ok(Some(status)) = guard.0.try_wait() {
            panic!("aiud exited early with status {status}");
        }
        thread::sleep(Duration::from_millis(35));
    }
    latest
}

fn wait_for_stable_bounds(
    guard: &mut ChildGuard,
    initial: (i32, i32, i32, i32),
    timeout: Duration,
) -> (i32, i32, i32, i32) {
    let pid = guard.0.id();
    let deadline = Instant::now() + timeout;
    let mut prev = initial;
    let mut stable_ticks = 0u8;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        if let Ok(Some(status)) = guard.0.try_wait() {
            panic!("aiud exited early with status {status}");
        }
        if let Some(cur) = find_aiud_layer_bounds(pid) {
            if cur == prev {
                stable_ticks += 1;
                if stable_ticks >= 4 {
                    return cur;
                }
            } else {
                prev = cur;
                stable_ticks = 0;
            }
        }
    }
    prev
}

fn grim_capture(bounds: (i32, i32, i32, i32), out_path: &Path) -> image::RgbaImage {
    let (x, y, w, h) = bounds;
    let geom = format!("{x},{y} {w}x{h}");
    let grim_status = Command::new("grim")
        .args(["-g", &geom])
        .arg(out_path)
        .status()
        .expect("failed to run grim");
    assert!(
        grim_status.success(),
        "grim failed capturing window geometry '{geom}'"
    );

    let img = image::open(out_path)
        .expect("screenshot is not a valid PNG")
        .into_rgba8();
    assert!(img.width() > 100 && img.height() > 100);

    let first = img.get_pixel(0, 0).0;
    let has_variance = img.pixels().any(|p| p.0 != first);
    assert!(
        has_variance,
        "Captured window screenshot '{}' appears completely blank",
        out_path.display()
    );
    img
}

fn mean_luma(img: &image::RgbaImage) -> f64 {
    let mut total = 0.0f64;
    let mut count = 0u64;
    for p in img.pixels() {
        let [r, g, b, _] = p.0;
        total += 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
        count += 1;
    }
    total / (count.max(1) as f64)
}

fn capture_scenario(
    bin: &Path,
    out_dir: &Path,
    name: &str,
    args: &[&str],
) -> (PathBuf, (i32, i32, i32, i32), image::RgbaImage) {
    let (mut guard, initial_bounds) = spawn_and_wait_bounds(bin, args);
    let final_bounds = wait_for_stable_bounds(&mut guard, initial_bounds, Duration::from_secs(3));
    thread::sleep(Duration::from_millis(240));
    let out_path = out_dir.join(format!("{name}.png"));
    let img = grim_capture(final_bounds, &out_path);
    drop(guard);
    (out_path, final_bounds, img)
}

#[test]
#[ignore = "requires active Hyprland Wayland session and grim; run via cargo test --test render_visual -- --ignored"]
fn render_all_mock_window_screenshots() {
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_aiud"));
    let out_dir = std::env::var_os("TEST_AIUD_SCREENSHOT_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("aiud-screenshots-{}", std::process::id()))
        });
    std::fs::create_dir_all(&out_dir).expect("create screenshot output dir");

    let cfg_dir = std::env::temp_dir().join(format!("aiud-test-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cfg_dir);
    std::fs::create_dir_all(&cfg_dir).expect("create temp config dir");
    let _visual_guard = TempVisualGuard {
        cfg_dir: cfg_dir.clone(),
        screenshots_dir: out_dir.clone(),
    };

    let cfg_path = cfg_dir.join("test_config.json");
    let opaque_dyn_cfg_path = cfg_dir.join("test_dynamic_opaque.json");
    let colors_path = cfg_dir.join("colors.json");
    let base_cfg = r#"{
  "bar_direction": "left",
  "window": {
    "layout": "vertical",
    "position": { "mode": "fixed", "vertical": "top", "horizontal": "right" },
    "sizing": { "mode": "dynamic", "width": 390, "height": 260, "card_width": 330, "max_height": 1150 },
    "transparent": true,
    "opacity": 0.92,
    "theme": "dark",
    "hide_close_button": false
  },
  "providers": []
}"#;
    std::fs::write(&cfg_path, base_cfg).expect("write test_config.json");
    std::fs::write(
        &opaque_dyn_cfg_path,
        base_cfg.replace("\"transparent\": true", "\"transparent\": false"),
    )
    .expect("write test_dynamic_opaque.json");
    std::fs::write(
        &colors_path,
        r##"{
  "mode": "dark",
  "window_bg": "#1a1f23",
  "surface_container": "#222a2f",
  "surface_container_high": "#2a343c",
  "outline_variant": "#5c6b75aa",
  "on_surface": "#f2f2f3",
  "on_surface_variant": "#afb3b6",
  "primary": "#75acd7",
  "primary_container": "#1f527b",
  "on_primary_container": "#e0e6eb",
  "track_bg": "#313f49",
  "warning": "#e0b050",
  "danger": "#fd4663",
  "error_container": "#741d2bcc",
  "on_error_container": "#ecdfe1",
  "skeleton": "#313f49",
  "button_hover": "#f2f2f31a"
}"##,
    )
    .expect("write sibling colors.json");
    let cfg_str = cfg_path.to_str().expect("utf8 path");

    {
        let (mut guard, init_bounds) = spawn_and_wait_bounds(
            &bin,
            &[
                "--config",
                cfg_str,
                "--mock",
                "--mock-delay-ms",
                "1500",
                "--layout",
                "vertical",
            ],
        );
        let before_bounds =
            wait_for_stable_bounds(&mut guard, init_bounds, Duration::from_millis(450));
        grim_capture(before_bounds, &out_dir.join("dynamic_loading_skeleton.png"));

        let grown_bounds =
            wait_for_layer_bounds_match(&mut guard, before_bounds, Duration::from_secs(5), |b| {
                b.3 > before_bounds.3
            });
        let after_bounds =
            wait_for_stable_bounds(&mut guard, grown_bounds, Duration::from_millis(500));
        thread::sleep(Duration::from_millis(240));
        assert!(
            after_bounds.3 > before_bounds.3,
            "Expected dynamic vertical window height to grow after data load: before={:?}, after={:?}",
            before_bounds,
            after_bounds
        );
        grim_capture(after_bounds, &out_dir.join("dynamic_loaded_resized.png"));
        drop(guard);
    }

    {
        let (mut guard, init_bounds) = spawn_and_wait_bounds(
            &bin,
            &[
                "--config",
                cfg_str,
                "--mock",
                "--mock-delay-ms",
                "1500",
                "--layout",
                "horizontal",
            ],
        );
        let before_bounds =
            wait_for_stable_bounds(&mut guard, init_bounds, Duration::from_millis(450));

        let grown_bounds =
            wait_for_layer_bounds_match(&mut guard, before_bounds, Duration::from_secs(5), |b| {
                b.2 > 390 && b.3 > before_bounds.3
            });
        let after_bounds =
            wait_for_stable_bounds(&mut guard, grown_bounds, Duration::from_millis(500));
        thread::sleep(Duration::from_millis(240));
        assert!(
            after_bounds.2 > 390 && after_bounds.3 > before_bounds.3,
            "Expected dynamic horizontal window to fit cards and grow vertically after data load: before={:?}, after={:?}",
            before_bounds,
            after_bounds
        );
        grim_capture(after_bounds, &out_dir.join("horizontal_dynamic.png"));
        drop(guard);
    }

    let (p1, b1, _img1) = capture_scenario(
        &bin,
        &out_dir,
        "horizontal_overflow_scroll",
        &[
            "--config",
            cfg_str,
            "--mock",
            "--layout",
            "horizontal",
            "--fixed-size",
            "760x480",
        ],
    );
    assert_eq!((b1.2, b1.3), (760, 480));

    let (p2, b2, img2) = capture_scenario(
        &bin,
        &out_dir,
        "dark_scrolled_bottom",
        &[
            "--config",
            cfg_str,
            "--mock",
            "--theme",
            "dark",
            "--scroll-bottom",
        ],
    );
    assert!(b2.3 <= 1150);

    let (p3, _b3, img3) = capture_scenario(
        &bin,
        &out_dir,
        "light_hide_close_button",
        &[
            "--config",
            cfg_str,
            "--mock",
            "--theme",
            "light",
            "--hide-close-button",
        ],
    );
    assert!(
        mean_luma(&img3) > mean_luma(&img2),
        "Expected light theme mean luminance ({}) to exceed dark theme ({})",
        mean_luma(&img3),
        mean_luma(&img2)
    );

    let (p4, b4, _img4) = capture_scenario(
        &bin,
        &out_dir,
        "fixed_overflow_scroll",
        &["--config", cfg_str, "--mock", "--fixed-size", "390x420"],
    );
    assert_eq!((b4.2, b4.3), (390, 420));

    let opaque_dyn_cfg_str = opaque_dyn_cfg_path.to_str().expect("utf8 path");
    let (p5, b5, img5) = capture_scenario(
        &bin,
        &out_dir,
        "dynamic_theme_horizontal",
        &[
            "--config",
            opaque_dyn_cfg_str,
            "--mock",
            "--layout",
            "horizontal",
            "--theme",
            "dynamic",
        ],
    );
    assert!(b5.2 > 390);
    let has_cool_blue = img5
        .pixels()
        .any(|p| p.0[2] > p.0[0].saturating_add(15) && p.0[2] > 140);
    assert!(
        has_cool_blue,
        "Expected dynamic theme screenshot to contain rendered cool-blue accent pixels from colors.json"
    );

    assert!(p1.exists() && p2.exists() && p3.exists() && p4.exists() && p5.exists());

    let (toggle_guard, toggle_bounds) =
        spawn_and_wait_bounds(&bin, &["--config", cfg_str, "--mock"]);
    assert!(toggle_bounds.2 > 100 && toggle_bounds.3 > 100);
    let toggle_pid = toggle_guard.0.id();
    let mut toggle_guard = toggle_guard;

    let mut second_cmd = Command::new(&bin);
    second_cmd.args(["--config", cfg_str, "--mock"]);
    let nvidia_icd = Path::new("/usr/share/vulkan/icd.d/nvidia_icd.json");
    if nvidia_icd.exists() {
        second_cmd.env("VK_ICD_FILENAMES", nvidia_icd);
    }
    let mut second_child = second_cmd
        .spawn()
        .expect("spawn second aiud invocation for toggle");
    let second_deadline = Instant::now() + Duration::from_secs(5);
    let second_status = loop {
        if let Some(status) = second_child
            .try_wait()
            .expect("poll second aiud invocation")
        {
            break status;
        }
        if Instant::now() >= second_deadline {
            let _ = second_child.kill();
            let _ = second_child.wait();
            panic!("Second aiud toggle invocation timed out");
        }
        thread::sleep(Duration::from_millis(25));
    };
    assert!(
        second_status.success(),
        "Second aiud toggle invocation failed: {second_status}"
    );

    let exit_deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = toggle_guard.0.try_wait().expect("poll toggled primary") {
            assert!(
                status.success(),
                "Toggled primary aiud exited cleanly failed: {status}"
            );
            break;
        }
        assert!(
            Instant::now() < exit_deadline,
            "Primary aiud (pid {toggle_pid}) did not close window and exit after toggle"
        );
        thread::sleep(Duration::from_millis(25));
    }
    assert!(find_aiud_layer_bounds(toggle_pid).is_none());

    let (_reopen_guard, reopen_bounds) =
        spawn_and_wait_bounds(&bin, &["--config", cfg_str, "--mock"]);
    assert!(reopen_bounds.2 > 100 && reopen_bounds.3 > 100);
}
