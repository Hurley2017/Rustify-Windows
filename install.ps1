<#
.SYNOPSIS
    Multi-level installer for Rustify-Windows.
.DESCRIPTION
    Reads catalog/apps.json, fetches the latest GitHub release for each selected
    Rust-based Windows replacement, optionally verifies SHA-256 checksums, and
    either lists, dry-runs, downloads, or installs them.
.EXAMPLE
    .\install.ps1 -List
.EXAMPLE
    .\install.ps1 -All -DryRun
.EXAMPLE
    .\install.ps1 -Apps rustyfiles,argus -Mode Portable -DownloadOnly
.EXAMPLE
    .\install.ps1 -All -Mode Setup
#>
[CmdletBinding()]
param(
    [string[]]$Apps,
    [switch]$All,
    [ValidateSet('Setup', 'Portable')]
    [string]$Mode = 'Setup',
    [ValidateSet('Auto', 'x64', 'arm64')]
    [string]$Arch = 'Auto',
    [string]$DownloadDir = (Join-Path $PSScriptRoot 'downloads'),
    [string]$PortableDir = (Join-Path $env:LOCALAPPDATA 'Rustify-Windows'),
    [string]$CatalogPath = (Join-Path $PSScriptRoot 'catalog\apps.json'),
    [switch]$List,
    [switch]$DryRun,
    [switch]$DownloadOnly,
    [switch]$SkipChecksum
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Ensure TLS 1.2 for Windows PowerShell 5.1
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Headers = @{
    'User-Agent' = 'Rustify-Windows-Installer/1.0'
    'Accept'     = 'application/vnd.github+json'
}

function Write-Step {
    param([string]$Message, [string]$Color = 'Cyan')
    Write-Host "[Rustify] $Message" -ForegroundColor $Color
}

function Write-Warn {
    param([string]$Message)
    Write-Host "[WARN]    $Message" -ForegroundColor Yellow
}

function Write-Err {
    param([string]$Message)
    Write-Host "[ERROR]   $Message" -ForegroundColor Red
}

function Get-HostArch {
    if ($Arch -ne 'Auto') { return $Arch }
    $raw = $env:PROCESSOR_ARCHITECTURE
    if ($env:PROCESSOR_ARCHITEW6432) { $raw = $env:PROCESSOR_ARCHITEW6432 }
    switch ($raw.ToUpperInvariant()) {
        'ARM64' { return 'arm64' }
        default { return 'x64' }
    }
}

function Format-Bytes {
    param([long]$Bytes)
    if ($Bytes -ge 1GB) { return '{0:N2} GB' -f ($Bytes / 1GB) }
    if ($Bytes -ge 1MB) { return '{0:N2} MB' -f ($Bytes / 1MB) }
    if ($Bytes -ge 1KB) { return '{0:N1} KB' -f ($Bytes / 1KB) }
    return "$Bytes B"
}

function Get-LatestRelease {
    param([string]$Repo)
    $uri = "https://api.github.com/repos/$Repo/releases/latest"
    return Invoke-RestMethod -Uri $uri -Headers $Headers -TimeoutSec 30
}

function Resolve-AppAsset {
    param(
        [pscustomobject]$App,
        [pscustomobject]$Release,
        [string]$TargetArch,
        [string]$PreferredMode
    )

    $archSpec = $App.assets.$TargetArch
    if ($null -eq $archSpec) {
        return $null
    }

    $preferredKey = $PreferredMode.ToLowerInvariant()
    $fallbackKey  = if ($preferredKey -eq 'portable') { 'setup' } else { 'portable' }

    $pattern = $archSpec.$preferredKey
    $usedMode = $PreferredMode
    $usedFallback = $false

    if ([string]::IsNullOrWhiteSpace($pattern)) {
        $pattern = $archSpec.$fallbackKey
        if (-not [string]::IsNullOrWhiteSpace($pattern)) {
            $usedMode = if ($fallbackKey -eq 'portable') { 'Portable' } else { 'Setup' }
            $usedFallback = $true
        } else {
            return $null
        }
    }

    $asset = $Release.assets | Where-Object { $_.name -match $pattern } | Select-Object -First 1
    if ($null -eq $asset) {
        return $null
    }

    $checksumAsset = $null
    if (-not [string]::IsNullOrWhiteSpace($App.checksumAsset)) {
        $checksumAsset = $Release.assets | Where-Object { $_.name -match $App.checksumAsset } | Select-Object -First 1
    }

    return [pscustomobject]@{
        Asset         = $asset
        ChecksumAsset = $checksumAsset
        ResolvedMode  = $usedMode
        UsedFallback  = $usedFallback
    }
}

function Test-AssetChecksum {
    param(
        [string]$FilePath,
        [string]$AssetName,
        [string]$ChecksumUrl
    )

    $tempSum = Join-Path $env:TEMP ("rustify-sums-" + [guid]::NewGuid().ToString('N') + '.txt')
    try {
        Invoke-WebRequest -Uri $ChecksumUrl -Headers $Headers -OutFile $tempSum -UseBasicParsing
        $lines = Get-Content -Path $tempSum
        $expected = $null

        foreach ($line in $lines) {
            $trimmed = $line.Trim()
            if ([string]::IsNullOrWhiteSpace($trimmed)) { continue }
            # Matches standard sha256sum format: "<hash>  <filename>" or "<hash> *<filename>"
            if ($trimmed -match '^([a-fA-F0-9]{64})\s+\*?(.+)$') {
                $hash = $matches[1].ToLowerInvariant()
                $name = ($matches[2].Trim() -replace '^\./', '')
                if ($name -eq $AssetName) {
                    $expected = $hash
                    break
                }
            }
        }

        if ($null -eq $expected) {
            Write-Warn "Checksum file did not contain an entry for '$AssetName'; skipping verification."
            return $true
        }

        $actual = (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -eq $expected) {
            Write-Step "SHA-256 verified for $AssetName" 'Green'
            return $true
        }

        Write-Err "SHA-256 mismatch for $AssetName!"
        Write-Err "  Expected: $expected"
        Write-Err "  Actual:   $actual"
        return $false
    } finally {
        if (Test-Path $tempSum) { Remove-Item -Path $tempSum -Force -ErrorAction SilentlyContinue }
    }
}

function Select-AppsInteractive {
    param([array]$AvailableApps)
    Write-Host ""
    Write-Host "Available Rustify-Windows apps:" -ForegroundColor Cyan
    for ($i = 0; $i -lt $AvailableApps.Count; $i++) {
        $a = $AvailableApps[$i]
        Write-Host ("  [{0}] {1,-12} (replaces {2}) - {3}" -f ($i + 1), $a.name, $a.replaces, $a.repo)
    }
    Write-Host "  [A] All apps"
    Write-Host "  [Q] Quit"
    Write-Host ""
    $choice = (Read-Host "Select apps (e.g. 1,3 or A)").Trim()

    if ($choice -match '^[Qq]$' -or [string]::IsNullOrWhiteSpace($choice)) {
        return @()
    }
    if ($choice -match '^[Aa]$') {
        return $AvailableApps
    }

    $selected = @()
    foreach ($token in ($choice -split '[,\s]+' | Where-Object { $_ })) {
        $idx = 0
        if ([int]::TryParse($token, [ref]$idx) -and $idx -ge 1 -and $idx -le $AvailableApps.Count) {
            $selected += $AvailableApps[$idx - 1]
        } else {
            $byId = $AvailableApps | Where-Object { $_.id -eq $token.ToLowerInvariant() } | Select-Object -First 1
            if ($byId) { $selected += $byId }
            else { Write-Warn "Ignoring unknown selection: '$token'" }
        }
    }
    return $selected | Select-Object -Unique
}

# --- Main ---

if (-not (Test-Path $CatalogPath)) {
    throw "Catalog file not found at '$CatalogPath'"
}

$catalog = Get-Content -Path $CatalogPath -Raw | ConvertFrom-Json
$enabledApps = @($catalog.apps | Where-Object { $_.enabled -eq $true })
$targetArch = Get-HostArch

Write-Host ""
Write-Host "=== Rustify-Windows Installer ===" -ForegroundColor Magenta
Write-Host "Architecture: $targetArch | Mode: $Mode | Apps in catalog: $($enabledApps.Count)" -ForegroundColor DarkGray

if ($List) {
    Write-Host ""
    foreach ($app in $enabledApps) {
        Write-Host "$($app.name) [$($app.id)] - replaces $($app.replaces)" -ForegroundColor White
        Write-Host "  Repo: $($app.repo)" -ForegroundColor DarkGray
        try {
            $rel = Get-LatestRelease -Repo $app.repo
            $resolved = Resolve-AppAsset -App $app -Release $rel -TargetArch $targetArch -PreferredMode $Mode
            if ($resolved) {
                $sizeStr = Format-Bytes $resolved.Asset.size
                $fallbackTag = if ($resolved.UsedFallback) { " (fallback to $($resolved.ResolvedMode))" } else { "" }
                $sumTag = if ($resolved.ChecksumAsset) { " | checksum: yes" } else { " | checksum: none" }
                Write-Host "  Latest: $($rel.tag_name) -> $($resolved.Asset.name) ($sizeStr)$fallbackTag$sumTag" -ForegroundColor Green
            } else {
                Write-Host "  Latest: $($rel.tag_name) -> no matching $targetArch asset" -ForegroundColor Yellow
            }
        } catch {
            Write-Host "  Latest: failed to fetch ($($_.Exception.Message))" -ForegroundColor Red
        }
    }
    if ($catalog.planned -and $catalog.planned.Count -gt 0) {
        Write-Host ""
        Write-Host "Planned (not yet in installer):" -ForegroundColor DarkYellow
        foreach ($p in $catalog.planned) {
            Write-Host "  - $($p.replaces) [$($p.status)]: $($p.notes)" -ForegroundColor DarkGray
        }
    }
    Write-Host ""
    exit 0
}

# Determine which apps to process
$selectedApps = @()
if ($All) {
    $selectedApps = $enabledApps
} elseif ($Apps -and $Apps.Count -gt 0) {
    $requestedIds = @()
    foreach ($item in $Apps) {
        $requestedIds += ($item -split ',' | ForEach-Object { $_.Trim().ToLowerInvariant() } | Where-Object { $_ })
    }
    foreach ($id in $requestedIds) {
        $match = $enabledApps | Where-Object { $_.id -eq $id } | Select-Object -First 1
        if ($match) {
            $selectedApps += $match
        } else {
            Write-Warn "Unknown app id '$id' (skipped)."
        }
    }
} else {
    $selectedApps = Select-AppsInteractive -AvailableApps $enabledApps
}

if (-not $selectedApps -or $selectedApps.Count -eq 0) {
    Write-Step "No apps selected. Exiting." 'Yellow'
    exit 0
}

if (-not $DryRun -and -not (Test-Path $DownloadDir)) {
    New-Item -ItemType Directory -Path $DownloadDir -Force | Out-Null
}

$results = @()

foreach ($app in $selectedApps) {
    Write-Host ""
    Write-Step "Processing $($app.name) ($($app.repo))..." 'Cyan'

    try {
        $release = Get-LatestRelease -Repo $app.repo
    } catch {
        Write-Err "Failed to fetch latest release for $($app.repo): $($_.Exception.Message)"
        $results += [pscustomobject]@{ App = $app.name; Status = 'Failed (API)'; Version = '-' }
        continue
    }

    $resolved = Resolve-AppAsset -App $app -Release $release -TargetArch $targetArch -PreferredMode $Mode
    if (-not $resolved) {
        Write-Warn "No compatible $targetArch release asset found for $($app.name) ($($release.tag_name))."
        $results += [pscustomobject]@{ App = $app.name; Status = 'Skipped (no asset)'; Version = $release.tag_name }
        continue
    }

    if ($resolved.UsedFallback) {
        Write-Warn "$($app.name) has no $Mode build for $targetArch; using $($resolved.ResolvedMode) instead."
    }

    $asset = $resolved.Asset
    $destPath = Join-Path $DownloadDir $asset.name
    $sizeStr = Format-Bytes $asset.size

    if ($DryRun) {
        Write-Host "  [DryRun] Version:  $($release.tag_name)" -ForegroundColor Gray
        Write-Host "  [DryRun] Asset:    $($asset.name) ($sizeStr)" -ForegroundColor Gray
        Write-Host "  [DryRun] URL:      $($asset.browser_download_url)" -ForegroundColor Gray
        Write-Host "  [DryRun] Dest:     $destPath" -ForegroundColor Gray
        if ($resolved.ChecksumAsset) {
            Write-Host "  [DryRun] Checksum: $($resolved.ChecksumAsset.name)" -ForegroundColor Gray
        } else {
            Write-Host "  [DryRun] Checksum: (not provided by upstream release)" -ForegroundColor DarkGray
        }
        $results += [pscustomobject]@{ App = $app.name; Status = "DryRun ($($resolved.ResolvedMode))"; Version = $release.tag_name }
        continue
    }

    Write-Step "Downloading $($asset.name) ($sizeStr)..." 'Gray'
    try {
        Invoke-WebRequest -Uri $asset.browser_download_url -Headers $Headers -OutFile $destPath -UseBasicParsing
    } catch {
        Write-Err "Download failed for $($app.name): $($_.Exception.Message)"
        $results += [pscustomobject]@{ App = $app.name; Status = 'Failed (download)'; Version = $release.tag_name }
        continue
    }

    if (-not $SkipChecksum -and $resolved.ChecksumAsset) {
        $ok = Test-AssetChecksum -FilePath $destPath -AssetName $asset.name -ChecksumUrl $resolved.ChecksumAsset.browser_download_url
        if (-not $ok) {
            Remove-Item -Path $destPath -Force -ErrorAction SilentlyContinue
            $results += [pscustomobject]@{ App = $app.name; Status = 'Failed (checksum)'; Version = $release.tag_name }
            continue
        }
    } elseif (-not $SkipChecksum) {
        Write-Warn "Upstream release does not publish a checksum file for $($app.name)."
    }

    if ($DownloadOnly) {
        Write-Step "Saved to $destPath" 'Green'
        $results += [pscustomobject]@{ App = $app.name; Status = 'Downloaded'; Version = $release.tag_name }
        continue
    }

    if ($resolved.ResolvedMode -eq 'Portable') {
        $appTargetDir = Join-Path $PortableDir $app.id
        if (-not (Test-Path $appTargetDir)) {
            New-Item -ItemType Directory -Path $appTargetDir -Force | Out-Null
        }

        if ($asset.name -match '\.zip$') {
            Write-Step "Extracting portable archive to $appTargetDir..." 'Gray'
            Expand-Archive -Path $destPath -DestinationPath $appTargetDir -Force
            Write-Step "Extracted $($app.name) to $appTargetDir" 'Green'
        } else {
            $exeDest = Join-Path $appTargetDir $asset.name
            Copy-Item -Path $destPath -Destination $exeDest -Force
            Write-Step "Copied portable executable to $exeDest" 'Green'
        }
        $results += [pscustomobject]@{ App = $app.name; Status = 'Installed (Portable)'; Version = $release.tag_name }
    } else {
        Write-Step "Launching installer for $($app.name)..." 'Green'
        try {
            $proc = Start-Process -FilePath $destPath -Wait -PassThru
            if ($proc.ExitCode -eq 0) {
                $results += [pscustomobject]@{ App = $app.name; Status = 'Installed (Setup)'; Version = $release.tag_name }
            } else {
                Write-Warn "$($app.name) installer exited with code $($proc.ExitCode)."
                $results += [pscustomobject]@{ App = $app.name; Status = "Exited ($($proc.ExitCode))"; Version = $release.tag_name }
            }
        } catch {
            Write-Err "Failed to run installer for $($app.name): $($_.Exception.Message)"
            $results += [pscustomobject]@{ App = $app.name; Status = 'Failed (install)'; Version = $release.tag_name }
        }
    }
}

Write-Host ""
Write-Host "=== Summary ===" -ForegroundColor Magenta
$results | Format-Table -AutoSize
