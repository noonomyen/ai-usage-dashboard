# Provider Logos

Bundled logos live in `assets/icons/` and are embedded via `include_bytes!`.

## 1. Antigravity

- Dark theme (white symbol): `https://antigravity.google/assets/brand/logos/antigravity-symbol-one-color-reverse.svg` -> `assets/icons/antigravity-light.svg`
- Light theme (dark symbol): `https://antigravity.google/assets/brand/logos/antigravity-symbol-one-color.svg` -> `assets/icons/antigravity-dark.svg`

## 2. OpenCode

- Light theme: `https://opencode.ai/brand/files/opencode-logo-light.svg` -> `assets/icons/opencode-light.svg`
- Dark theme: `https://opencode.ai/brand/files/opencode-logo-dark.svg` -> `assets/icons/opencode-dark.svg`

## 3. Mistral / Mistral Vibe

- Reference URLs:
  - `https://cms.mistral.ai/api/documents/file/Icon-Mistral-Black.png`
  - `https://cms.mistral.ai/api/documents/file/Icon-Mistral-White.png`
- Direct automated downloads from `cms.mistral.ai` returned HTTP 403, so `assets/icons/mistral.svg` was copied from `mistral-vibe` (`distribution/zed/icons/mistral_vibe.svg`) and is tinted dynamically using the active `on_surface` theme color.

## 4. Vercel AI Gateway

- Source: `https://vercel.com/geist/brands`
- Light theme (black symbol): `assets/icons/vercel-dark.svg`
- Dark theme (white symbol): `assets/icons/vercel-light.svg`
