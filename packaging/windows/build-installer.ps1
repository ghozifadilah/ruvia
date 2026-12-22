param(
    [string]$Version = "0.1.0",
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Push-Location $RepoRoot
try {
    $CleanVersion = $Version.TrimStart("v")

    if (-not $SkipCargoBuild) {
        Write-Host "Building Ruvia release binaries..." -ForegroundColor Cyan
        cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }

    $RuviaExe = Join-Path $RepoRoot "target\release\ruvia.exe"
    $McpExe = Join-Path $RepoRoot "target\release\ruvia-mcp.exe"
    if (-not (Test-Path $RuviaExe) -or -not (Test-Path $McpExe)) {
        throw "Missing release binaries in target\release. Run without -SkipCargoBuild."
    }

    $DistDir = Join-Path $RepoRoot "dist"
    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null

    # Locate Inno Setup compiler (ISCC.exe)
    $IsccCmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $IsccPath = if ($IsccCmd) { $IsccCmd.Source } else { $null }
    if (-not $IsccPath) {
        $Candidates = @(
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
            "${env:LOCALAPPDATA}\Programs\Inno Setup 6\ISCC.exe"
        )
        foreach ($cand in $Candidates) {
            if ($cand -and (Test-Path $cand)) {
                $IsccPath = $cand
                break
            }
        }
    }
    if (-not $IsccPath) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install via: winget install --id JRSoftware.InnoSetup"
    }

    $IssPath = Join-Path $RepoRoot "packaging\windows\ruvia.iss"
    Write-Host "Compiling Windows installer with $IsccPath ..." -ForegroundColor Cyan
    & $IsccPath "/DMyAppVersion=$CleanVersion" $IssPath
    if ($LASTEXITCODE -ne 0) {
        throw "ISCC.exe failed with exit code $LASTEXITCODE"
    }

    # Build portable ZIP archive
    $PortableStage = Join-Path $DistDir "portable-stage"
    if (Test-Path $PortableStage) {
        Remove-Item -Recurse -Force $PortableStage
    }
    New-Item -ItemType Directory -Path $PortableStage -Force | Out-Null
    Copy-Item $RuviaExe -Destination $PortableStage
    Copy-Item $McpExe -Destination $PortableStage
    Copy-Item (Join-Path $RepoRoot "README.md") -Destination $PortableStage
    New-Item -ItemType File -Path (Join-Path $PortableStage "portable.flag") -Force | Out-Null

    $PortableZip = Join-Path $DistDir "Ruvia-$CleanVersion-win64-portable.zip"
    if (Test-Path $PortableZip) {
        Remove-Item -Force $PortableZip
    }
    Compress-Archive -Path (Join-Path $PortableStage "*") -DestinationPath $PortableZip -CompressionLevel Optimal
    Remove-Item -Recurse -Force $PortableStage

    # Generate SHA-256 checksums
    $SetupExe = Join-Path $DistDir "Ruvia-Setup-$CleanVersion-x64.exe"
    $ChecksumsPath = Join-Path $DistDir "SHA256SUMS.txt"
    $Lines = @()
    foreach ($artifact in @($SetupExe, $PortableZip)) {
        if (Test-Path $artifact) {
            $hash = (Get-FileHash -Path $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
            $name = Split-Path -Leaf $artifact
            $Lines += "$hash  $name"
        }
    }
    Set-Content -Path $ChecksumsPath -Value ($Lines -join "`n") -Encoding ASCII

    Write-Host "Done! Artifacts created in $DistDir :" -ForegroundColor Green
    Get-ChildItem -Path $DistDir | Select-Object Name, Length | Format-Table -AutoSize
}
finally {
    Pop-Location
}
