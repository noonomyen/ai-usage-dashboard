# Custom Provider Guide

A `custom` provider executes a binary or script directly (no shell wrapper), reads its `stdout` JSON (`<= 4 MiB`), validates it, and renders a card.

## Config Entry

```json
{
  "type": "custom",
  "enabled": true,
  "name": "Example Gateway",
  "command": "/home/user/.config/aiud/scripts/check_usage.sh",
  "args": ["--json"],
  "icon": "/home/user/.config/aiud/icons/example.svg",
  "timeout_ms": 5000,
  "secret_key": "example_token"
}
```

- `icon`: optional path to `.svg` or raster (`.png`, `.jpg`, `.webp`), regular file `<= 4 MiB`, raster dimensions `<= 4096x4096`.
- `secret_key`: optional key from `secrets.json`; injected as env var `AIUD_SECRET`.
- Environment isolation: `aiud` clears inherited env vars and passes only `PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `TERM`, `TZ`, `TMPDIR`, `WAYLAND_DISPLAY`, `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `XDG_*`, `LC_*`, plus `AIUD_SECRET` if configured.
- Redaction: non-zero exit codes log truncated `stderr` with any `AIUD_SECRET` value replaced by `[REDACTED]`.

## Output JSON Contract

Top-level object must contain **exactly one** of `"items"` or `"groups"` (non-empty), and no unknown fields (`deny_unknown_fields`).

### Flat Items

```json
{
  "items": [
    {
      "kind": "bar",
      "title": "Token Budget",
      "description": "Monthly allowance",
      "mode": "budget",
      "value": 250000,
      "max": 1000000,
      "unit": "token",
      "semantics": "left",
      "resets_at": "2027-01-01T00:00:00Z"
    },
    {
      "kind": "credit",
      "title": "Balance",
      "value": 12.5,
      "unit": "USD"
    }
  ]
}
```

### Grouped Subcards (1 level)

```json
{
  "groups": [
    {
      "title": "Account A",
      "description": "Optional subtitle",
      "items": [
        {
          "kind": "bar",
          "title": "5h Window",
          "mode": "percent",
          "value": 25.0,
          "semantics": "used",
          "resets_at": "2026-12-31T18:00:00Z"
        }
      ]
    }
  ]
}
```

### Field Reference & Validation

- `kind`: `"bar"` or `"credit"`.
- `title`: required non-empty string.
- `description`: optional string; blank strings are ignored.
- `resets_at`: optional RFC3339 timestamp string (e.g. `2026-12-31T18:00:00Z`).
- For `kind: "bar"`:
  - `mode`: `"percent"` (default) or `"budget"`.
  - `semantics`: `"used"` (default) or `"left"`.
  - `value`: finite number (`0.0..=100.0` when `mode == "percent"`; `>= 0.0` when `mode == "budget"`).
  - `max`: required positive finite number when `mode == "budget"`.
  - `unit`: required non-empty string when `mode == "budget"` (e.g. `"USD"`, `"token"`, `"req"`).
- For `kind: "credit"`:
  - `value`: finite number.
  - `unit`: required non-empty string (`"%"` renders without a space, e.g. `40%`; others render as `<value> <unit>`).

## Minimal Script Example

```bash
#!/usr/bin/env sh
set -eu

# Token comes from AIUD_SECRET if "secret_key" is set in aiud.json
cat <<'EOF'
{
  "items": [
    {
      "kind": "bar",
      "title": "Monthly",
      "mode": "budget",
      "value": 25.0,
      "max": 100.0,
      "unit": "USD",
      "semantics": "used",
      "resets_at": "2027-01-01T00:00:00Z"
    },
    {
      "kind": "credit",
      "title": "Bonus Credits",
      "value": 250,
      "unit": "credit"
    }
  ]
}
EOF
```
