# Architecture

`aiud` is a single-window, strictly read-only Wayland dashboard.

```mermaid
flowchart LR
    CLI["CLI + Abstract Socket Mutex"] --> CFG["Read config + theme"]
    CFG --> WIN["Open GPUI Window (Skeleton)"]
    WIN --> FETCH["Worker Threads (aiud-fetch)"]
    FETCH --> PARSE["Provider Parser -> RawProviderOutput"]
    PARSE --> VAL["validate_raw_output -> ProviderData"]
    VAL --> UI["Card Renderer + Dynamic Resize + Smooth Scroll"]
```

## Runtime Flow

1. **Single-instance coordination** (`src/app/instance.rs`):
   - Scopes an abstract Linux Unix domain socket (`@aiud-<uid>-<hash>`) by UID, `WAYLAND_DISPLAY`, resolved config path, and `--mock`.
   - First launch binds the socket and listens for authenticated `TOGGLE <token>` commands.
   - Second launch sends `TOGGLE <token>` and exits; the running instance drops the listener, closes its window, and exits.
2. **Read-only configuration** (`src/config/`):
   - Reads `aiud.json`, `secrets.json` (`0600`), and `colors.json` from `~/.config/aiud/` (or sibling directory of `--config`); `secrets.json` is read lazily by `aiud-fetch` workers.
   - `aiud` never writes, creates, locks, or modifies files or OS keyring entries (enforced statically in `tests/code_quality.rs`).
3. **Window startup & theme** (`src/main.rs`, `src/ui/theme.rs`):
   - Opens a Wayland `wlr-layer-shell` window (`fixed`) or standard window (`floating`) immediately with skeleton placeholders.
   - In `dynamic` theme mode, spawns a 250ms watcher on `colors.json` and falls back to Dark mode if `colors.json` is missing or deleted.
4. **Concurrent fetching & validation** (`src/app/orchestrator.rs`, `src/providers/`, `src/domain/`):
   - Each enabled provider runs on a dedicated `aiud-fetch` thread guarded by `InFlightGuard` and an atomic `generation` counter, waking the UI via `ToggleSignal` (zero polling).
   - Ready cards keep their current data dimmed during refreshes (stale-while-revalidate).
   - All built-in and custom outputs normalize into `RawProviderOutput` and pass `validate_raw_output` before reaching `ProviderData`.
5. **Rendering & sizing** (`src/app/sizing.rs`, `src/ui/`):
   - Renders either flat metric items or one-level grouped subcards via shared UI components.
   - In `dynamic` sizing mode, measures prepainted card bounds and resizes whenever the clamped target dimensions change across skeleton, loaded, or refreshed states, alongside reveal and smooth scroll animations.
