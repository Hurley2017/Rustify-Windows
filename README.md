# Rustify-Windows

Curated catalog and lightweight **Rust** installer CLI (`rustify.exe`) for replacing heavy native Windows applications with fast, open-source Rust alternatives.

## Pinned Replacements (v0.1.0)

| Windows Native App | Rust Replacement | Repository | Builds |
| :--- | :--- | :--- | :--- |
| **File Explorer** (`explorer.exe`) | **Rustyfiles** | [gelenmedya/rustyfiles](https://github.com/gelenmedya/rustyfiles) | Setup & Portable (x64, ARM64) |
| **Windows Search** | **Anything** | [PierrunoYT/Anything](https://github.com/PierrunoYT/Anything) | Setup (x64) |
| **Task Manager** (`taskmgr.exe`) | **Argus** | [Ray-lea/Argus](https://github.com/Ray-lea/Argus) | Setup & Portable (x64, ARM64) |

## Planned / Deferred

- **Device Manager (`devmgmt.msc`)** — Deferred for now due to limited true drop-in Rust replacements. Initial candidates to revisit: [`mosyahi/mydevice`](https://github.com/mosyahi/mydevice) and [`orinimron123/DriverExplorer`](https://github.com/orinimron123/DriverExplorer).

## Usage (Rust CLI)

Download `rustify-windows-x64.exe` (or `arm64`) from the [Releases](https://github.com/Hurley2017/Rustify-Windows/releases) page, or build from source with `cargo build --release`.

```powershell
# Inspect the catalog and check latest GitHub release versions
.\rustify.exe --list

# Preview downloads and checksums without modifying anything
.\rustify.exe --all --dry-run

# Interactive menu
.\rustify.exe

# Download only (verifies SHA-256 when provided by upstream)
.\rustify.exe --all --download-only

# Install selected apps in Portable mode (falls back to Setup if unavailable)
.\rustify.exe --apps rustyfiles,argus --mode portable

# Install all pinned apps via their Setup installers
.\rustify.exe --all --mode setup
```

> **Note:** A lightweight PowerShell fallback ([`install.ps1`](install.ps1)) is also included in the repo if you prefer running a script without downloading a binary.

## CLI Options

| Flag | Description |
| :--- | :--- |
| `-l, --list` | Lists catalog apps, latest release tags, asset names, sizes, and checksum availability. |
| `--dry-run` | Shows exact download URLs and destination paths without downloading or installing. |
| `--download-only` | Downloads assets to `--download-dir` (default `.\downloads`) and verifies SHA-256 if published. |
| `--all` | Selects all enabled apps in `catalog/apps.json`. |
| `-a, --apps <ids>` | Comma-separated app IDs (e.g., `rustyfiles,argus`). |
| `-m, --mode setup\|portable` | Prefer standard setup installers or portable builds (default: `setup`). |
| `--arch auto\|x64\|arm64` | Override host CPU architecture detection (default: `auto`). |
| `--catalog <path>` | Override the embedded [`catalog/apps.json`](catalog/apps.json) manifest. |
| `--skip-checksum` | Skip SHA-256 verification. |

## Adding New Apps

The installer embeds [`catalog/apps.json`](catalog/apps.json) at build time and also supports `--catalog <path>` at runtime. To add another Rust replacement, append an entry under `apps` with its `id`, `name`, `replaces`, GitHub `repo`, optional `checksumAsset` regex, and per-architecture asset filename regexes.

## License

MIT. Each installed application is distributed under its own upstream open-source license.
