# Configuration

All `aiud` files live in the same directory: `~/.config/aiud/` (or `$XDG_CONFIG_HOME/aiud/` when `XDG_CONFIG_HOME` is an absolute path), or next to the path passed to `--config <PATH>`.

- `aiud.json`: dashboard and provider settings (`<= 1 MiB`, symlinks allowed).
- `secrets.json`: JSON object (`{"key": "value"}`) holding API tokens. Must be a regular non-symlink file with no group/other permissions (`mode & 0o077 == 0`, e.g. `0600`, `<= 1 MiB`).
- `colors.json`: dynamic theme palette used when `window.theme` is `"dynamic"` (`<= 4 MiB`, symlinks allowed; see [Noctalia Template](noctalia-template.md)). Custom provider `icon` files also allow symlinks (`<= 4 MiB`).

## Top-Level Fields (`aiud.json`)

All structs use `deny_unknown_fields`.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `bar_direction` | `"left" \| "used"` | `"left"` | Controls whether usage bars display remaining or consumed quota. |
| `window` | object | see below | Window layout, positioning, sizing, transparency, and theme. |
| `providers` | array | `antigravity`, `opencode`, `mistral-vibe` | Ordered list of provider objects rendered as cards. |

### `window`

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `layout` | `"vertical" \| "horizontal"` | `"vertical"` | Card stack direction. |
| `position` | object | see below | Window anchor and edge margins. |
| `sizing` | object | see below | Initial dimensions and dynamic sizing limits. |
| `transparent` | bool | `true` | Enables transparent Wayland surface layers. |
| `opacity` | float | `0.92` | Must be `0.0..=1.0`. |
| `theme` | `"dark" \| "light" \| "dynamic"` | `"dark"` | `"dynamic"` reads `colors.json`. |
| `hide_close_button` | bool | `false` | Hides top-right close button (`q` / `Esc` still quit). |

### `window.position`

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `mode` | `"fixed" \| "floating"` | `"fixed"` | `"fixed"` uses `wlr-layer-shell`; `"floating"` uses a normal window. |
| `vertical` | `"top" \| "center" \| "bottom"` | `"top"` | Vertical screen anchor (`fixed` mode). |
| `horizontal` | `"left" \| "center" \| "right"` | `"right"` | Horizontal screen anchor (`fixed` mode). |
| `margin` | `{ top, right, bottom, left }` | `12.0` each | Non-negative pixels applied on anchored edges. |

### `window.sizing`

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `mode` | `"dynamic" \| "fixed"` | `"dynamic"` | `"dynamic"` resizes to fit loaded cards; `"fixed"` stays at `width x height`. |
| `width` | float | `390.0` | Initial (or fixed) width, `>= 220.0`. |
| `height` | float | `260.0` | Initial (or fixed) height, `>= 120.0`. |
| `card_width` | float \| null | `null` (`340.0`) | Card width in `horizontal` layout, `>= 220.0`. |
| `max_width` | float \| null | `null` | Optional max width (`>= width` in `fixed` mode, `>= 220.0` in `dynamic`). |
| `max_height` | float \| null | `780.0` | Optional max height (`>= height` in `fixed` mode, `>= 120.0` in `dynamic`). |

### `providers`

Each item selects `"type"`:

- Built-in (`"antigravity"`): `enabled` (`true`), `name`, `timeout_ms` (default `8000`, validated `100..=300000`). `secret_key` is disallowed.
- API built-ins (`"opencode"`, `"mistral-vibe"`, `"vercel-ai-gateway"`): `enabled` (`true`), `name`, `timeout_ms` (default `5000`, validated `100..=300000`), `secret_key` (key name in `secrets.json`).
- Custom (`"custom"`): `enabled` (`true`), `name`, `command` (required), `args`, `icon`, `timeout_ms` (default `5000`, validated `100..=300000`), `secret_key`.

Title format:

- Built-ins: `<Provider>` or `<Provider> - <name>`.
- Custom: `<name>` or `"Custom"`.

## Example

`~/.config/aiud/aiud.json`:

```json
{
  "bar_direction": "left",
  "window": {
    "layout": "horizontal",
    "position": {
      "mode": "fixed",
      "vertical": "top",
      "horizontal": "right",
      "margin": { "top": 6, "right": 6, "bottom": 6, "left": 6 }
    },
    "sizing": {
      "mode": "dynamic",
      "width": 390,
      "height": 260,
      "card_width": 340,
      "max_width": null,
      "max_height": null
    },
    "transparent": true,
    "opacity": 0.9,
    "theme": "dynamic",
    "hide_close_button": true
  },
  "providers": [
    { "type": "antigravity", "enabled": true },
    { "type": "opencode", "enabled": true, "name": "Personal", "secret_key": "opencode_personal" },
    { "type": "mistral-vibe", "enabled": true, "secret_key": "mistral" },
    { "type": "vercel-ai-gateway", "enabled": true, "secret_key": "vercel" }
  ]
}
```

`~/.config/aiud/secrets.json` (`chmod 0600`):

```json
{
  "opencode_personal": "oc_sk_example",
  "mistral": "mstrl_example",
  "vercel": "vck_example"
}
```
