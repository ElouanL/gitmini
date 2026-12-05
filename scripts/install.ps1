# Install the latest gitmini release on Windows (PowerShell 5.1 or newer):
#
#   irm https://raw.githubusercontent.com/ElouanL/gitmini/master/scripts/install.ps1 | iex
#
# Downloads the per-user NSIS installer, checks it against the release SHA256SUMS and runs it silently.
# No administrator rights are needed.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Windows PowerShell 5.1 does not enable TLS 1.2 by default.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = 'ElouanL/gitmini'
$work = Join-Path ([IO.Path]::GetTempPath()) ('gitmini-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $base = "https://github.com/$repo/releases/latest/download"
    # Release assets are served as application/octet-stream, so `.Content` is a byte array: save to a file and read it.
    $manifestFile = Join-Path $work 'latest.json'
    Invoke-WebRequest -Uri "$base/latest.json" -OutFile $manifestFile -UseBasicParsing
    $manifest = Get-Content -Raw -Path $manifestFile | ConvertFrom-Json
    $version = ([string]$manifest.version).TrimStart('v')
    if ($version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') { throw "Unexpected version in latest.json: $version" }
    $asset = "gitmini_${version}_x64-setup.exe"
    $tag = "v$version"

    Write-Host "Downloading $asset..."
    $installer = Join-Path $work $asset
    Invoke-WebRequest -Uri "https://github.com/$repo/releases/download/$tag/$asset" -OutFile $installer -UseBasicParsing
    $sums = Join-Path $work 'SHA256SUMS'
    Invoke-WebRequest -Uri "https://github.com/$repo/releases/download/$tag/SHA256SUMS" -OutFile $sums -UseBasicParsing

    $expected = $null
    foreach ($line in (Get-Content -Path $sums)) {
        $fields = $line.Trim() -split '\s+', 2
        if ($fields.Count -eq 2 -and $fields[1].TrimStart('*') -eq $asset) { $expected = $fields[0]; break }
    }
    if (-not $expected) { throw "$asset is not listed in SHA256SUMS" }
    $actual = (Get-FileHash -Path $installer -Algorithm SHA256).Hash
    if ($actual -ne $expected.ToUpperInvariant()) { throw "Checksum mismatch for $asset (expected $expected, got $actual)" }
    Write-Host 'Checksum verified.'

    # Per-user NSIS installer: /S is silent and installs for the current user only.
    $process = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "The installer exited with code $($process.ExitCode)" }
    Write-Host "Installed gitmini $version."

    # gitmini drives the git on PATH and needs 2.30 or newer.
    $git = Get-Command git -ErrorAction SilentlyContinue
    if ($git) {
        $text = (& git --version) -join ' '
        if ($text -match '(\d+)\.(\d+)') {
            if ([int]$Matches[1] -lt 2 -or ([int]$Matches[1] -eq 2 -and [int]$Matches[2] -lt 30)) {
                Write-Warning "$text is older than 2.30; gitmini needs git 2.30 or newer."
            }
        } else {
            Write-Warning 'Could not read the git version; gitmini needs git 2.30 or newer.'
        }
    } else {
        Write-Warning 'git was not found in PATH; gitmini needs git 2.30 or newer.'
    }
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
