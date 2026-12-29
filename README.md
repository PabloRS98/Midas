<div align="center">

<img src="assets/static/logo.png" width="96" height="96" alt="Midas Logo">

# Midas v2.0

**Self-hosted personal finance & investment tracker — rewritten in Rust for speed, privacy, and zero lock-in.**

[![CI](https://github.com/PabloRS98/Midas/actions/workflows/ci.yml/badge.svg)](https://github.com/PabloRS98/Midas/actions/workflows/ci.yml)
[![GHCR](https://img.shields.io/badge/ghcr.io-PabloRS98%2FMidas-2496ED?logo=docker&logoColor=white)](https://github.com/PabloRS98/Midas/pkgs/container/midas)
[![License: MIT](https://img.shields.io/badge/License-MIT-d4af37.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/PabloRS98/Midas?color=10b981)](https://github.com/PabloRS98/Midas/releases/latest)

</div>

---

## Downloads

| Platform | Package | Link |
| --- | --- | --- |
| **Windows** | `.exe` (NSIS, ES/EN) / `.msi` | [Download from Latest Release](https://github.com/PabloRS98/Midas/releases/latest) |
| **Linux** | `.AppImage` / `.deb` | [Download from Latest Release](https://github.com/PabloRS98/Midas/releases/latest) |
| **macOS** | `.dmg` | [Download from Latest Release](https://github.com/PabloRS98/Midas/releases/latest) |
| **Docker** | `linux/amd64`, `linux/arm64` | `docker pull ghcr.io/pablors98/midas:latest` |

> **Note on unsigned desktop installers:** Desktop binaries are built transparently via GitHub Actions and are currently unsigned. Your OS may display a standard SmartScreen (Windows) or Gatekeeper (macOS) warning on first launch.

---

## Screenshots

| Dashboard | FIRE Monte Carlo |
| :---: | :---: |
| ![Dashboard](docs/screenshots/dashboard.png) | ![FIRE Monte Carlo](docs/screenshots/fire.png) |

| Holdings (`Activos`) | Mobile (`390×844`) |
| :---: | :---: |
| ![Activos](docs/screenshots/activos.png) | <img src="docs/screenshots/mobile.png" width="260" alt="Mobile Dashboard"> |

---

## What's New in v2.0

- **Modular Onboarding Wizard (`/bienvenida`)**: Choose from 3 presets or toggle all **11 independent modules** (Investments, Transactions, Budgets, Recurring, Goals, Liabilities, Shared Expenses, Rebalancing, Tax/FIFO, FIRE, Voice/AI) so your sidebar only shows what you use.
- **Advanced FIRE Simulator (`/fire`)**: Deterministic + seeded Monte Carlo simulation (P5/P25/P50/P75/P95 fan chart), inflation & fee drag, **Wilson 95% CI**, 3-scenario comparator, and 30-year drawdown test.
- **Smooth SPA-like HTMX + Animations**: Partial swaps (zero full-page reloads on ranges, tabs, and filters), Anime.js micro-interactions, AutoAnimate FLIP lists, rolling KPI digits, plus a **Reduced Motion** toggle and **Normal / Large / Very Large** accessible text size selector.
- **Multicurrency Transfers**: Explicit immutable `source`, `target`, and `fee` legs with exact `Decimal` math and transparent `rounding_difference`.
- **7 WCAG AA Themes**: Midnight Blue, Midas Dark, OLED Black, Nordic Slate, Vintage Light, Olympus Light, and Clean Light — instant switching with zero external CDN dependencies.
- **FIFO / AEAT Tax Engine**: Automatic lot matching and realized capital gains/losses reports.
- **Shared Expenses (Splitwise-style)**: Group splits, settlements, and balance tracking.
- **Super-Importer**: Multi-bank & broker CSV import with duplicate detection and rule-based auto-categorization.
- **BYOK Wizards**: Optional Bring-Your-Own-Key integrations (Alpha Vantage, Finnhub, CoinGecko, AI reports) tested right from `/ajustes`.
- **Differential Docker ↔ Desktop Sync**: Run Midas locally, as a thin client against your homelab Docker instance, or in hybrid `sync_docker` mode via `/api/sync/changes` and `/api/sync/apply`.
- **Midas Wrapped (`/wrapped.png`)**: On-demand PNG summary card generated in pure Rust with `?privacy=1` percentage-only mode.
- **Hardened Security by Default**: Argon2id password hashing, HMAC-signed session cookies, global double-submit CSRF protection (`_csrf`, `csrf_token`, `X-CSRF-Token`), strict CSP (`script-src 'self'`), SSRF protection, and read-only non-root Docker container.

---

## Quick Start (Docker)

```bash
cp .env.example .env
docker compose up -d
```

Open `http://127.0.0.1:8001` in your browser. The container runs as UID `1000` (`appuser`) with `read_only: true`, `cap_drop: [ALL]`, `no-new-privileges:true`, and persists SQLite data + automatic backups in the `midas_data` volume (`/data`).

### Automatic v1 → v2 Migration

Point `DB_PATH` (default `/data/finance.db`) at an existing Midas v1 SQLite database. On startup, `midas-server` creates a pre-migration online backup in `BACKUPS_DIR` (`/data/backups`), runs idempotent schema migrations, and verifies `PRAGMA integrity_check` before accepting requests.

---

## Configuration

| Variable | Aliases | Default | Description |
| --- | --- | --- | --- |
| `MIDAS_HOST` | `MIDAS_BIND`, `FINANCE_HOST`, `FINANCE_BIND`, `HOST` | `127.0.0.1` (`0.0.0.0` in Docker) | Bind interface |
| `MIDAS_PORT` | `FINANCE_PORT`, `PORT` | `8001` (`8000` in Docker) | HTTP listen port |
| `MIDAS_DB_PATH` | `FINANCE_DB_PATH`, `DB_PATH` | `./data/midas.db` | SQLite database file |
| `MIDAS_BACKUPS_DIR` | `FINANCE_BACKUPS_DIR`, `BACKUPS_DIR` | `<data_dir>/backups` | Backup directory |
| `MIDAS_ATTACHMENTS_DIR` | `FINANCE_ATTACHMENTS_DIR`, `ATTACHMENTS_DIR` | `<data_dir>/attachments` | Uploaded attachments directory |
| `MIDAS_BASE_CURRENCY` | `FINANCE_BASE_CURRENCY` | `EUR` | Default display currency |
| `MIDAS_DEFAULT_LANG` | `FINANCE_DEFAULT_LANG` | `es` | Default UI language (`es`/`en`) |
| `MIDAS_DEFAULT_THEME` | `FINANCE_DEFAULT_THEME` | `midnight-blue` | Default visual theme |
| `MIDAS_ENABLE_AUTH` | `FINANCE_ENABLE_AUTH` | `false` | Optional HTTP Basic Auth layer |
| `MIDAS_SESSION_SECRET` | `FINANCE_SESSION_SECRET` | auto-generated | HMAC signing secret |
| `MIDAS_SYNC_TOKEN` | — | empty | Shared token for `/api/sync/*` |
| `MIDAS_REPORTE_TOKEN` | — | empty | Shared token for `/api/reporte-ia/*` |
| `MIDAS_DESKTOP_MODE` | — | `local` | Desktop mode: `local`, `sync_docker`, `remote` |
| `MIDAS_DESKTOP_REMOTE_URL` | — | empty | Remote server URL for `remote`/`sync_docker` |

See [`.env.example`](.env.example) for the complete list.

---

## Development

```bash
# Check formatting
cargo fmt --all -- --check

# Lint headless workspace crates
cargo clippy --workspace --exclude midas-desktop -- -D warnings

# Run all tests (no WebKit/GTK libs required)
cargo test --workspace

# Inspect resolved desktop configuration
cargo run -p midas-desktop -- --print-config

# Run the web server locally
cargo run -p midas-server
```

---

## License

Released under the [MIT License](LICENSE). Bundled third-party assets (Inter OFL 1.1, Chart.js MIT, HTMX BSD-2, Anime.js MIT, AutoAnimate MIT) are attributed in [`NOTICE`](NOTICE).

---

## Support

Midas is free, local-first, and open-source. If it helps you keep your finances clear, you can support its development:

[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-pablors-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/pablors)
