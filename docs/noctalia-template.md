# Noctalia Dynamic Theme Setup

When `"theme": "dynamic"` is set in `aiud.json`, `aiud` reads `colors.json` next to `aiud.json` (default: `~/.config/aiud/colors.json`) and polls metadata every 250ms for live reloads. If `colors.json` is missing or deleted, `aiud` falls back to Dark mode until a valid `colors.json` appears.

## 1. Template File

Copy `assets/noctalia/aiud-colors.json` to `~/.config/noctalia/templates/aiud.json`:

```json
{
  "mode": "{{mode}}",
  "window_bg": "{{colors.surface.default.hex}}",
  "surface_container": "{{colors.surface_container.default.hex}}",
  "surface_container_high": "{{colors.surface_container_high.default.hex}}",
  "outline_variant": "{{colors.outline_variant.default.hex}}aa",
  "on_surface": "{{colors.on_surface.default.hex}}",
  "on_surface_variant": "{{colors.on_surface_variant.default.hex}}",
  "primary": "{{colors.primary.default.hex}}",
  "primary_container": "{{colors.primary_container.default.hex}}",
  "on_primary_container": "{{colors.on_primary_container.default.hex}}",
  "track_bg": "{{colors.surface_container_highest.default.hex}}",
  "warning": "{{colors.terminal_normal_yellow.default.hex}}",
  "danger": "{{colors.error.default.hex}}",
  "error_container": "{{colors.error_container.default.hex}}cc",
  "on_error_container": "{{colors.on_error_container.default.hex}}",
  "skeleton": "{{colors.surface_container_highest.default.hex}}",
  "button_hover": "{{colors.on_surface.default.hex}}1a"
}
```

## 2. Noctalia User Template Config

Save at `~/.config/noctalia/aiud.toml`:

```toml
[theme.templates.user.aiud]
input_path = "$XDG_CONFIG_HOME/noctalia/templates/aiud.json"
output_path = "$XDG_CONFIG_HOME/aiud/colors.json"
```

Note:

- All 17 keys are required (`deny_unknown_fields`); hex values accept `#RRGGBB` or `#RRGGBBAA`.
- `colors.json` must resolve to a regular file `<= 4 MiB` (symlinks are allowed).
- Alpha on `window_bg`, `surface_container`, and `surface_container_high` is always controlled by `window.transparent` and `window.opacity` in `aiud.json`.
- `mode` must be `"dark"` or `"light"` (used for dark/light built-in SVG icon selection).
