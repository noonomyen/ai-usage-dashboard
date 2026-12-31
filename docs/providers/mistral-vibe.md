# Mistral Vibe (`mistral-vibe`)

Queries Mistral billing budget over HTTPS (`timeout_ms` default: `5000`).

## Endpoint & Auth

- URL: `GET https://api.mistral.ai/v1/billing/budget`
- Header: `Authorization: Bearer <api_key>`
- API key lookup order:
  1. `secret_key` in `aiud.json` -> `~/.config/aiud/secrets.json`
  2. `MISTRAL_API_KEY` env var
  3. `$VIBE_HOME/.env` or `~/.vibe/.env` (`MISTRAL_API_KEY=...`, non-symlink `0600` file `<= 1 MiB`)
  4. Read-only OS keyring lookup (`service = "ai.mistral.vibe"`, `user = "MISTRAL_API_KEY"`, max 2s)

Note: API keys from Mistral Console require the `see_org_inference_usage` permission.

## Expected Input

```json
{
  "vibe_budget": {
    "usage_percentage": 25.0,
    "included": true,
    "initial_budget": 100.0,
    "currency": "USD",
    "reset_at": "2027-01-01T00:00:00Z",
    "windows": [
      {
        "name": "month",
        "amount": 100.0,
        "used": 25.0,
        "usage_percentage": 25.0,
        "resets_at": "2027-01-01T00:00:00Z"
      }
    ]
  },
  "api_budget": {
    "usage_percentage": 50.0,
    "included": true,
    "initial_budget": 100.0,
    "currency": "USD",
    "reset_at": "2027-01-01T00:00:00Z",
    "windows": []
  },
  "merged": false
}
```

## Parsing Rules

- Emits `Vibe` and `API` groups when `included` is `true`, or when `included` is omitted/`null` and `initial_budget > 0` (`included: false` disables the group even if `initial_budget > 0`).
- Uses `Budget` bars (`used` / `amount` in `currency`, defaulting to `"USD"`, `semantics: used`) when positive amounts exist, otherwise falls back to `Percent` bars. Window names are capitalized (blank becomes `"Window"`); if `windows` is empty, emits a single `"Month"` item derived from `initial_budget` and `usage_percentage` (or `Percent` if `initial_budget` is absent/`<= 0`).
- `merged == true` suppresses `api_budget` whenever `vibe_budget` emits items; if `Vibe` is the sole emitted group, its items flatten to top-level regardless of `merged` (while a lone `API` group remains wrapped in `"API"`).
- Invalid `reset_at` / `resets_at` timestamps warn and fall back to `null`; HTTP 404 returns `Unavailable`.
