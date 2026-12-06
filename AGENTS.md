# AGENTS.md

Single-binary Rust crate (`mon_app`, edition 2024). Real-time Linux TUI built
on `ratatui` + `crossterm`, with metrics from `sysinfo` and args from `clap`.
No library target, CI, or build script.

- `src/main.rs` — CLI parsing, terminal init/restore, timed event loop, kill execution, config persistence, `systemctl`/`journalctl` and `ss` execution.
- `src/cli.rs` — `clap` args (`--refresh-ms`, `--tab` incl. `processes`/`services`/`ports`/`network`).
- `src/config.rs` — persisted `AppConfig` (`theme`, `refresh_ms`) in `~/.config/mon_app/config.toml`.
- `src/theme.rs` — `ThemeKind`/`Theme` palettes (`Default`, Catppuccin Mocha, Nord, Dracula, Matrix).
- `src/system.rs` — `sysinfo` metrics, process list, networks/disks, thermal sensors, battery (`starship-battery`), SIGTERM helper.
- `src/services.rs` — `systemctl list-units` JSON parsing, service filtering/summary, `journalctl` preview, command execution.
- `src/ports.rs` — `ss -tunapH` parsing, socket filtering/sorting/summary, address scope classification, command execution.
- `src/app.rs` — navigation, timer, logs, process sort/filter/selection, services selection/filter/search, ports selection/filter/search, history, kill confirmation (TTY-free).
- `src/ui.rs` — layout/rendering, process table, services table + journal preview, ports table + summary, network/disk split, hardware/energy block, thermal table, Braille history/throughput charts, popups; smoke-tested via `TestBackend`.

## Commands

```sh
cargo run                                              # defaults: 1000 ms, overview
cargo run -- --refresh-ms 500 --tab performance        # CLI options
cargo run -- --tab processes                           # interactive process list
cargo run -- --tab services                            # systemd services + journal
cargo run -- --tab ports                               # open ports & connections
cargo run -- --tab network                             # network & disks
cargo check --all-targets
cargo test                         # unit + TestBackend render tests
cargo test <name>                  # run a single test by name
cargo clippy --all-targets -- -D warnings
cargo fmt --check                  # or `cargo fmt` to apply
```

Toolchain: edition 2024 needs Rust >= 1.85 (local toolchain is 1.100).

## Gotchas

- Live refresh relies on `event::poll(app.time_until_refresh())`, not blocking
  `event::read()`. Keep the timeout or metrics stop updating until a keypress.
- `sysinfo` CPU usage is diff-based; `SystemMonitor::new` sleeps
  `MINIMUM_CPU_UPDATE_INTERVAL` before the first sample. Removing it shows 0%.
- Refresh bounds (250–5000 ms) are enforced twice: `clap` range and `App`.
- Process kills are queued by `App` (`y` in the popup), executed in `main` via
  `SystemMonitor::terminate_process` (SIGTERM), then logged. The UI never kills.
- Process sort/filter/selection live in `App::visible_processes`; keep the
  single source of truth there rather than sorting inside `ui.rs`.
- CPU/RAM history is a 60-sample `VecDeque` in `App`, pushed only in
  `apply_snapshot` (i.e. on refresh, not on keypress).
- Network rates divide `received()`/`transmitted()` deltas by the measured
  elapsed time in `SystemMonitor::refresh`; network history (60 samples) lives
  in `SystemSnapshot`, not `App`.
- `Networks::refresh(true)` drops removed interfaces; `lo` is hidden only when
  another interface exists. `tmpfs`, `devtmpfs`, `squashfs`, `overlay` disks are
  filtered out in `collect_disks`.
- Thermal sensors come from `sysinfo::Components`; `None`/`NaN` values are
  sanitized and such sensors sort last. Colour thresholds live in
  `ThermalLevel` (green < 65 °C, yellow 65–80 °C, red > 80 °C).
- `starship-battery` only reports system batteries (peripheral `scope=Device`
  entries like mice are ignored). `SystemSnapshot::battery` is `Option`, so a
  desktop without a battery renders "Alimentation secteur" and never errors.
- `App::with_theme` is the production constructor; `App::new` (default theme)
  is `#[cfg(test)]` for TTY-free tests.
- Theme/refresh changes set `config_dirty`; `main` calls `config::save` on the
  next loop iteration. A missing or corrupted TOML always falls back to
  defaults and logs `ConfigStatus`.
- `--refresh-ms` is now `Option<u64>`: CLI value wins, otherwise the persisted
  `refresh_ms` (clamped 250–5000) is used.
- Global `t` cycles themes except in search mode or the kill popup; Settings
  also accepts `←`/`→`. In Settings `a` toggles alerts, `n` toggles desktop
  notifications and `T` sends a test notification; all three mark `config_dirty`
  so `main` persists `config.toml`.
- `?` opens a modal help popup (`Échap`/`?`/`q` closes it, other keys are
  swallowed); `z` toggles Zen mode (main panel only, `[ZEN]` in the header).
  Mouse capture is enabled in `main` and always disabled before
  `ratatui::restore()` (panic hook included); left-click in the sidebar selects
  the tab and the wheel scrolls the active list or navigates the menu.
- Services are fetched on demand, never during `SystemMonitor::refresh`:
  `App` only raises flags, and `main` runs `services::fetch_services` /
  `fetch_journal` between draws. Entering the tab auto-focuses the table;
  `Tab`/`←` returns to the sidebar so `j`/`k` can change sections again.
- In the Services tab `f` toggles the failed-only filter, `/` filters on unit
  name/description (live, `Échap` clears), `r` forces a `systemctl` refresh and
  each selection change queues a `journalctl -n 25` preview. Missing
  `systemctl`/`journalctl` or a parse error is surfaced in the UI and logs, never
  panicked on; unit names starting with `-` are refused before spawning.
- Service sort/filter/selection live in `App::visible_services`; the UI never
  re-filters. `systemctl` already returns units sorted by name.
- Ports are fetched on demand like services: `App` raises
  `ports_refresh_requested` and `main` runs `ports::fetch_sockets()` between
  draws. Entering the tab auto-focuses the socket table (`Tab`/`←` returns to
  the sidebar). In the tab `l` toggles all sockets vs `LISTEN` only, `/` filters
  live on port number or process name (`Échap` clears), and `r` refreshes.
- Containers are fetched on demand the same way (`containers_refresh_requested`,
  `containers::fetch_containers()`). Entering the tab auto-focuses the table;
  the bottom panel shows `logs --tail 25` of the selection. In the tab `a`
  toggles all vs running only, `/` filters on name/image, `s` starts (or stops
  with `y` confirmation), `R` restarts (with confirmation), `r` refreshes.
  Docker is preferred when both runtimes exist; missing runtimes, daemon
  errors and `-*` IDs degrade to UI messages, never panics.
- `src/ports.rs` parses the header-less `ss -tunapH` output: six whitespace
  columns then the `users:(("name",pid=…))` tail (which may contain spaces).
  IPv6 endpoints keep their brackets (`[::]:22`); sorting puts `LISTEN` first,
  then `ESTAB`, then by ascending local port. A missing `ss`, a non-zero exit or
  unreadable process info degrades to `-`/no PID instead of panicking. Wildcard
  binds (`0.0.0.0`, `*`, `[::]`) are highlighted versus `127.0.0.1`/`[::1]`.
- Socket sort/filter/selection live in `App::visible_ports`; the UI never
  re-filters.
- The git repo has **no commits yet** — all files are untracked, so `git log`
  and `git diff` show nothing until an initial commit is made.
- `.gitignore` only excludes `/target`; `Cargo.lock` is not ignored and should
  be committed for this binary crate.

## Conventions Interface CLI / TUI
- **Arguments** : utilise `clap` avec la macro `#[derive(Parser)]`.
- **Interactions** : privilégie `cliclack` (ou `inquire`) pour les questions séquentielles, et `ratatui` uniquement pour les vues plein écran.
- **Restauration du terminal (si Ratatui)** : restaure toujours l'état normal du terminal (`ratatui::restore()`) même en cas de panique (`panic`), afin de ne jamais laisser le terminal de l'utilisateur cassé.
- **Tests** : sépare la logique métier du rendu visuel pour que `cargo test` puisse tester les fonctions sans nécessiter un vrai TTY.
