# AI Usage Dashboard (aiud)

Lightweight AI usage dashboard for Wayland desktops, built with Rust and GPUI.

## Build and Run

```bash
cargo build --release
./target/release/aiud
```

CLI flags:

- `--config <PATH>`
- `--theme <light|dark|dynamic>`
- `--layout <horizontal|vertical>`
- `--fixed-size <WxH>`
- `--hide-close-button`
- `--mock`, `--mock-delay-ms <MS>`, `--scroll-bottom`
- `-V, --version`, `-h, --help`

## Usage

1. Put your config in `~/.config/aiud/aiud.json` and API keys in `~/.config/aiud/secrets.json` (`chmod 0600 ~/.config/aiud/secrets.json`). See [Configuration](docs/config.md).
2. Launch `./target/release/aiud` (running it again with the same UID, `WAYLAND_DISPLAY`, config path, and `--mock` toggles the open window closed).
3. Controls:
   - `F5` or right-click background: refresh all providers
   - Right-click a card: refresh that provider
   - Mouse wheel (`Shift` + wheel for horizontal): scroll
   - `q`, `Escape`, or close button: quit

## Docs

- [Architecture](docs/architecture.md)
- [Configuration](docs/config.md)
- [Custom Providers](docs/custom-provider.md)
- [Noctalia Dynamic Theme](docs/noctalia-template.md)
- [Provider Logos](docs/provider-logo.md)
- Providers: [Antigravity](docs/providers/antigravity.md), [OpenCode Go](docs/providers/opencode.md), [Mistral Vibe](docs/providers/mistral-vibe.md), [Vercel AI Gateway](docs/providers/vercel-ai-gateway.md)
