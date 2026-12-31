# Architecture

`aiud` is a single-window, strictly read-only Wayland dashboard.

```mermaid
flowchart LR
    CLI["CLI + XDG UDS/flock Mutex"] --> CFG["Read config + theme"]
    CFG --> WIN["Open GPUI Window (Skeleton)"]
    WIN --> FETCH["Worker Threads (aiud-fetch)"]
    FETCH --> PARSE["Provider Parser -> RawProviderOutput"]
    PARSE --> VAL["validate_raw_output -> ProviderData"]
    VAL --> UI["Card Renderer + Dynamic Resize + Smooth Scroll"]
```

## Runtime Flow

1. **Single-instance coordination** (`src/app/instance.rs`):
   - Verifies `$XDG_RUNTIME_DIR` is an absolute, non-symlink, owner-only (`mode & 0o077 == 0`) directory owned by the current UID, scoped by UID, `WAYLAND_DISPLAY`, resolved config path, and `--mock`.
   - First launch acquires `flock` (`File::try_lock()`) on `aiud-<hash>.lock` (`0600`), removes any stale socket file safely, binds `aiud-<hash>.sock` (`0600`), and listens for `TOGGLE` commands.
   - Second launch hits `WouldBlock` on the lock, sends `TOGGLE` over the socket, and exits; the running instance closes its window, unlinks the socket while still holding the lock, releases `flock`, and exits.
2. **Read-only configuration** (`src/config/`):
   - Reads `aiud.json`, `secrets.json` (`mode & 0o077 == 0`, e.g. `0600`), and `colors.json` from `~/.config/aiud/` (or sibling directory of `--config`); `secrets.json` is read lazily by `aiud-fetch` workers.
   - Outside `src/app/instance.rs`, `aiud` never writes, creates, locks, or modifies files; OS keyring writes are forbidden everywhere (enforced statically in `tests/code_quality.rs`).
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

## Code Rules

- **Strict read-only enforcement** (`tests/code_quality.rs`):
  - Filesystem write, lock, create, remove, rename, permission, and bind APIs are forbidden outside `src/app/instance.rs` (which is exempted solely for its runtime lockfile and Unix domain socket inside `$XDG_RUNTIME_DIR`).
  - OS keyring mutation APIs (`set_password`, `set_secret`, `delete_password`, `delete_credential`) are forbidden across the entire crate.
  - `Command::new` is permitted only inside `src/providers/`.
- **Provider isolation & token hygiene**:
  - Provider implementations must not refresh or modify tokens/keys belonging to the user's client, and should choose an isolated approach so the user's client is not disrupted by external interference.
  - Other approaches include:
    - Querying usage through the client's CLI if it supports that.
    - Using an API key generated from the provider's console.
    - Maintaining a separate, independent auth session.
    - Reusing an existing token/key read-only without writing it back or refreshing it manually.
