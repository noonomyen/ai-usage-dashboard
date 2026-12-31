# OpenCode Go (`opencode`)

Queries OpenCode Go usage windows and optional budget rules over HTTPS (`timeout_ms` default: `5000`).

## Endpoints & Auth

- Primary URL: `GET https://opencode.ai/zen/go/v1/usage`
- Optional budget URL: `GET https://opencode.ai/console/api/policies/current-budgets`
- Header: `Authorization: Bearer <token>`
- Token lookup order:
  1. `secret_key` in `aiud.json` -> `~/.config/aiud/secrets.json`
  2. `~/.local/share/opencode/auth.json` (`$XDG_DATA_HOME/opencode/auth.json`, `<= 1 MiB`), using `opencode-go.access` when `type == "oauth"`, otherwise `opencode-go.key` or `opencode-go.access`.

## Expected Input

Usage response:

```json
{
  "usage": {
    "rolling": { "percent": 25.0, "resetsAt": "2026-12-31T12:00:00Z", "status": "ok" },
    "weekly": { "percent": 50.0, "resetsAt": 1798718400 },
    "monthly": { "percent": 75.0, "resetsAt": 1798718400000 }
  }
}
```

Optional budgets response (`current-budgets`):

```json
[
  {
    "scope": "monthly",
    "limitDollars": 50.0,
    "spentDollars": 12.5,
    "resetsAt": "2027-01-01T00:00:00Z"
  }
]
```

## Parsing Rules

- `rolling`, `weekly`, `monthly` become `Percent` bars (`semantics: used`, clamped to `0..=100`, titles `5h Rolling`, `Weekly`, `Monthly`).
- `status == "rate-limited"` adds description `"Rate limited"`.
- `resetsAt` accepts RFC3339 string, Unix seconds, or Unix milliseconds (`> 10_000_000_000`); invalid timestamps warn and fall back to `null`.
- Valid `current-budgets` entries (`limitDollars > 0`, `spentDollars >= 0`) append `Budget` bars in `USD` (`semantics: used`), titled `Budget (<scope>)` when `scope` is non-empty or `Budget` otherwise. Non-2xx, network, or parse failures on `current-budgets` log a warning without failing the primary usage fetch.
