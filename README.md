# Rustify-Windows

Curated catalog and multi-level PowerShell installer for replacing heavy native Windows applications with fast, lightweight, open-source **Rust** alternatives.

## Pinned Replacements (v1)

| Windows Native App | Rust Replacement | Repository | Builds |
| :--- | :--- | :--- | :--- |
| **File Explorer** (`explorer.exe`) | **Rustyfiles** | [gelenmedya/rustyfiles](https://github.com/gelenmedya/rustyfiles) | Setup & Portable (x64, ARM64) |
| **Windows Search** | **Anything** | [PierrunoYT/Anything](https://github.com/PierrunoYT/Anything) | Setup (x64) |
| **Task Manager** (`taskmgr.exe`) | **Argus** | [Ray-lea/Argus](https://github.com/Ray-lea/Argus) | Setup & Portable (x64, ARM64) |

## Planned / Deferred

- **Device Manager (`devmgmt.msc`)** — Deferred for now due to limited true drop-in Rust replacements. Initial candidates to revisit: [`mosyahi/mydevice`](https://github.com/mosyahi/mydevice) and [`orinimron123/DriverExplorer`](https://github.com/orinimron123/DriverExplorer).

## Usage

Requires Windows PowerShell 5.1+ (built into Windows 10/11).

```powershell
# Inspect the catalog and check latest GitHub release versions
.\install.ps1 -List

# Preview downloads and checksums without modifying anything
.\install.ps1 -All -DryRun

# Interactive menu
.\install.ps1

# Download only (verifies SHA-256 when provided by upstream)
.\install.ps1 -All -DownloadOnly

# Install selected apps in Portable mode (falls back to Setup if unavailable)
.\install.ps1 -Apps rustyfiles,argus -Mode Portable

# Install all pinned apps via their Setup installers
.\install.ps1 -All -Mode Setup
```

### Installer Options

| Flag | Description |
| :--- | :--- |
| `-List` | Lists catalog apps, latest release tags, asset names, sizes, and checksum availability. |
| `-DryRun` | Shows exact download URLs and destination paths without downloading or installing. |
| `-DownloadOnly` | Downloads assets to `-DownloadDir` (default `.\downloads`) and verifies SHA-256 if published. |
| `-All` | Selects all enabled apps in `catalog/apps.json`. |
| `-Apps <ids>` | Comma-separated app IDs (e.g., `rustyfiles,argus`). |
| `-Mode Setup\|Portable` | Prefer standard setup installers or portable builds (default: `Setup`). |
| `-Arch Auto\|x64\|arm64` | Override host CPU architecture detection (default: `Auto`). |
| `-SkipChecksum` | Skip SHA-256 verification. |

## Adding New Apps

The installer reads [`catalog/apps.json`](catalog/apps.json) dynamically. To add another Rust replacement, append an entry under `apps` with its `id`, `name`, `replaces`, GitHub `repo`, optional `checksumAsset` regex, and per-architecture asset filename regexes.

## License

Each installed application is distributed under its own upstream open-source license.
