# Antigravity (`antigravity`)

Queries local usage via the `agy` CLI (`timeout_ms` default: `8000`).

## Source & Command

- Command: `agy usage --json`
- Credentials: managed by `agy` CLI (`secret_key` in `aiud.json` is disallowed).

## Expected Input

```json
{
  "command": {
    "data": {
      "groups": [
        {
          "name": "Gemini Models",
          "buckets": [
            {
              "name": "Weekly Limit Remaining",
              "window": "weekly",
              "remaining_fraction": 0.75,
              "reset_time": "2026-12-31T12:00:00Z"
            }
          ]
        }
      ]
    }
  }
}
```

## Parsing Rules

- Each entry in `groups` maps to a `UsageGroup` (`description: null`).
- Each bucket maps to a `Percent` bar with `semantics: left` (`remaining_fraction * 100.0`, snapping `[-1e-6, 0.0)` to `0.0` and `(100.0, 100.0 + 1e-6]` to `100.0`).
- Title becomes `<window>` if `name` is empty and `window` is non-empty, or `<name> (<window>)` if `window` is non-empty and not already in `name`.
- `reset_time` is optional RFC3339.
