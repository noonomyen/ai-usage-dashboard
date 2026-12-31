# Vercel AI Gateway (`vercel-ai-gateway`)

Queries Vercel AI Gateway coding-agent credits and Token Pass limits over HTTPS (`timeout_ms` default: `5000`).

## Endpoint & Auth

- URL: `GET https://ai-gateway.vercel.sh/coding-agent/v1/credits`
- Header: `Authorization: Bearer <api_key>`
- API key lookup order:
  1. `secret_key` in `aiud.json` -> `~/.config/aiud/secrets.json`
  2. `AI_GATEWAY_API_KEY` env var

## Expected Input

Credits only:

```json
{
  "balance": "75.00",
  "total_used": "25.00",
  "token_pass": null
}
```

With Token Pass:

```json
{
  "balance": "0",
  "total_used": "0",
  "token_pass": {
    "granted": "100.00",
    "remaining": "75.00",
    "resets_at": "2027-01-01T00:00:00Z",
    "window": {
      "limit": "20.00",
      "used": "5.00",
      "resets_at": "2026-12-31T15:00:00Z"
    }
  }
}
```

## Parsing Rules

- `balance` and `total_used` accept string or numeric decimals and map to `Credit` items (`Balance`, `Total Used` in `USD`).
- `token_pass` maps to `Monthly` (`(granted - remaining).max(0.0) / granted` in `USD`, or `Monthly Remaining` credit when `granted` is omitted/`null` or `<= 0`) and `5h Window` (`used / limit` in `USD`, defaulting `used` to `0.0` when omitted/`null` and allowing overage).
- If both `token_pass` and non-zero credits exist, emits two groups: `Token Pass` and `Credits`; otherwise emits flat items.
