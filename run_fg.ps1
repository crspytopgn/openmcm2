param(
    [ValidateSet("Option1", "Option2")]
    [string]$Mode = "Option1",
    [ValidateSet("2x", "3x", "4x", "5x", "6x", "dynamic")]
    [string]$Multiplier = "4x",
    [string]$Quality = "high",
    [switch]$NoNVSmooth,
    [ValidateSet("dx12", "vulkan")]
    [string]$Backend = "dx12",
    [string]$GameDir = $env:MCM2_GAME_DIR,
    [string]$DlssUnlockedDir = $env:DLSS_UNLOCKED_DIR,
    [string]$HiresDir = $env:MCM2_HIRES_DIR
)

$ErrorActionPreference = "Stop"

$openMcm2Dir = $PSScriptRoot
$releaseDir  = Join-Path $openMcm2Dir "target\release"
$exePath     = Join-Path $releaseDir "mm2-viewer.exe"

if (-not $HiresDir) {
    $HiresDir = Join-Path $openMcm2Dir "textures-hires"
}

if (-not $GameDir) {
    $parentDir = Split-Path $openMcm2Dir -Parent
    $gameCandidates = @(
        (Join-Path $openMcm2Dir "GAME"),
        (Join-Path $openMcm2Dir "mcm2")
    )
    if ($parentDir) {
        $gameCandidates += @(
            (Join-Path $parentDir "GAME"),
            (Join-Path $parentDir "mcm2")
        )
        $gameCandidates += @(Get-ChildItem -Path $parentDir -Directory -Filter "*Motocross*Madness*2*" -ErrorAction SilentlyContinue | ForEach-Object { Join-Path $_.FullName "mcm2" })
    }
    $GameDir = $gameCandidates | Where-Object { $_ -and (Test-Path (Join-Path $_ "TERAFORM")) } | Select-Object -First 1
}

if (-not $DlssUnlockedDir) {
    $parentDir = Split-Path $openMcm2Dir -Parent
    $dlssCandidates = @(
        (Join-Path $openMcm2Dir "third_party\dlss-unlocked"),
        (Join-Path $openMcm2Dir "dlss-unlocked")
    )
    if ($parentDir) {
        $dlssCandidates += (Join-Path $parentDir "dlss-unlocked")
    }
    $DlssUnlockedDir = ($dlssCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1)
    if (-not $DlssUnlockedDir) {
        $DlssUnlockedDir = if ($parentDir) { Join-Path $parentDir "dlss-unlocked" } else { Join-Path $openMcm2Dir "dlss-unlocked" }
    }
}

$dllVersionDir   = Join-Path $DlssUnlockedDir "Dll version"
$nvsmoothSrc     = Join-Path $DlssUnlockedDir "SM86\smooth-motion.asi"

$badVersionDll = Join-Path $releaseDir "version.dll"
$dxgiDst       = Join-Path $releaseDir "dxgi.dll"
$iniDst        = Join-Path $releaseDir "OptiScaler.ini"
$optiSubDst    = Join-Path $releaseDir "OptiScaler"

if (-not (Test-Path $exePath)) {
    throw "mm2-viewer.exe not found at $exePath"
}

function Get-PeStackInfo([string]$Path) {
    $fs = [System.IO.File]::OpenRead($Path)
    try {
        $br = New-Object System.IO.BinaryReader($fs)
        $fs.Position = 0x3C
        $pe = $br.ReadInt32()
        $fs.Position = $pe + 24
        $magic = $br.ReadUInt16()
        if ($magic -eq 0x20B) {
            $fs.Position = $pe + 96
            $reserve = $br.ReadUInt64()
            $commit  = $br.ReadUInt64()
            return "Reserve=$([math]::Round($reserve / 1MB, 2)) MiB (0x$($reserve.ToString('X'))), Commit=$([math]::Round($commit / 1KB, 0)) KiB"
        }
        return "Non-PE32+ (magic=0x$($magic.ToString('X')))"
    } finally {
        $fs.Dispose()
    }
}

$exeItem   = Get-Item $exePath
$stackInfo = Get-PeStackInfo $exePath

# Clean up raw smooth-motion.asi copied as version.dll (not a real version.dll proxy; causes 0xC0000005)
if ((Test-Path $badVersionDll) -and (Test-Path $nvsmoothSrc)) {
    if ((Get-Item $badVersionDll).Length -eq (Get-Item $nvsmoothSrc).Length) {
        Remove-Item -Path $badVersionDll -Force
        Write-Host "[i] Removed raw smooth-motion.asi copy at version.dll (preventing 0xC0000005)" -ForegroundColor Yellow
    }
}

# 1. Stage OptiScaler / FG modules
if ($NoNVSmooth) {
    foreach ($f in @($badVersionDll, $dxgiDst, $iniDst, (Join-Path $releaseDir "nvngx.dll_dlssnr.dll"), (Join-Path $releaseDir "nvngx_dlssnr.dll"))) {
        if (Test-Path $f) { Remove-Item -Path $f -Force }
    }
    if (Test-Path $optiSubDst) { Remove-Item -Path $optiSubDst -Recurse -Force }
    Write-Host "[i] Cleared OptiScaler/FG DLLs (-NoNVSmooth)" -ForegroundColor Yellow
} elseif ($Mode -eq "Option1") {
    $optiDllSrc = Join-Path $dllVersionDir "OptiScaler.dll"
    $optiIniSrc = Join-Path $dllVersionDir "OptiScaler.ini"
    $nvSmoothPkgSrc = Join-Path $dllVersionDir "nvsmooth30.dll"

    foreach ($d in @((Join-Path $optiSubDst "dlssg_sm86"), (Join-Path $optiSubDst "streamline"))) {
        if (Test-Path $d) { Remove-Item -Path $d -Recurse -Force }
    }

    if (Test-Path $optiDllSrc) {
        New-Item -ItemType Directory -Path $optiSubDst -Force | Out-Null
        Copy-Item -Path $optiDllSrc -Destination $dxgiDst -Force
        if (Test-Path $optiIniSrc) {
            $iniRaw = Get-Content -Path $optiIniSrc -Raw
            $iniRaw = $iniRaw -replace '(?m)^External\s*=.*', 'External=false'
            $iniRaw = $iniRaw -replace '(?m)^MfgUnlock\s*=.*', 'MfgUnlock=false'
            $iniRaw = $iniRaw -replace '(?m)^AdaMfgUnlock\s*=.*', 'AdaMfgUnlock=false'
            $iniRaw = $iniRaw -replace '(?m)^AmpereMfgUnlock\s*=.*', 'AmpereMfgUnlock=false'
            $iniRaw = $iniRaw -replace '(?m)^SmoothMotion\s*=.*', 'SmoothMotion=true'
            [System.IO.File]::WriteAllText($iniDst, $iniRaw, (New-Object System.Text.UTF8Encoding($false)))
        }
        $d3d12CoreSrc = Join-Path $dllVersionDir "D3D12Core.dll"
        if (Test-Path $d3d12CoreSrc) {
            Copy-Item -Path $d3d12CoreSrc -Destination (Join-Path $optiSubDst "D3D12Core.dll") -Force
        }
        $smoothToCopy = if (Test-Path $nvSmoothPkgSrc) { $nvSmoothPkgSrc } else { $nvsmoothSrc }
        if (Test-Path $smoothToCopy) {
            Copy-Item -Path $smoothToCopy -Destination (Join-Path $optiSubDst "nvsmooth30.dll") -Force
        }
        Write-Host "[+] Option1: Staged OptiScaler (dxgi.dll, SmoothMotion=true) + NVSmooth30" -ForegroundColor Green
    } else {
        Write-Warning "OptiScaler package not staged yet at '$dllVersionDir'."
        Write-Host "    To stage it: cd '$DlssUnlockedDir'; .\build-optiscaler.ps1 -DownloadLatest" -ForegroundColor Yellow
        Write-Host "    Launching OpenMCM2 cleanly on DX12 without NVSmooth30 for now..." -ForegroundColor Yellow
    }
} else {
    # Option2: Native Streamline (sl.interposer.dll) + DLSS-G + OptiScaler + dlssg_sm86 MFG (2X-6X)
    $optiDllSrc = Join-Path $dllVersionDir "OptiScaler.dll"
    $optiIniSrc = Join-Path $dllVersionDir "OptiScaler.ini"
    $slSrc      = Join-Path $dllVersionDir "streamline"
    $sm86Src    = Join-Path $dllVersionDir "dlssg_sm86"

    if (-not (Test-Path $optiDllSrc) -or -not (Test-Path $slSrc) -or -not (Test-Path $sm86Src)) {
        throw "Option2 requires staged OptiScaler + streamline + dlssg_sm86 under '$dllVersionDir'."
    }
    $smoothDst = Join-Path $optiSubDst "nvsmooth30.dll"
    if (Test-Path $smoothDst) { Remove-Item -Path $smoothDst -Force }

    New-Item -ItemType Directory -Path $optiSubDst -Force | Out-Null
    Copy-Item -Path $optiDllSrc -Destination $dxgiDst -Force
    foreach ($nrDll in @("nvngx.dll_dlssnr.dll", "nvngx_dlssnr.dll")) {
        $src = Join-Path $dllVersionDir $nrDll
        if (Test-Path $src) { Copy-Item -Path $src -Destination (Join-Path $releaseDir $nrDll) -Force }
    }
    $d3d12CoreSrc = Join-Path $dllVersionDir "D3D12Core.dll"
    if (Test-Path $d3d12CoreSrc) {
        Copy-Item -Path $d3d12CoreSrc -Destination (Join-Path $optiSubDst "D3D12Core.dll") -Force
    }
    $slDst = Join-Path $optiSubDst "streamline"
    $sm86Dst = Join-Path $optiSubDst "dlssg_sm86"
    foreach ($d in @($slDst, $sm86Dst)) {
        if (Test-Path $d) { Remove-Item -Path $d -Recurse -Force }
    }
    Copy-Item -Path $slSrc -Destination $slDst -Recurse -Force
    Copy-Item -Path $sm86Src -Destination $sm86Dst -Recurse -Force

    if (Test-Path $optiIniSrc) {
        $maxFrames = switch ($Multiplier) {
            "2x" { "1" }
            "3x" { "2" }
            "4x" { "3" }
            "5x" { "4" }
            "6x" { "5" }
            default { "3" }
        }
        $iniRaw = Get-Content -Path $optiIniSrc -Raw
        $iniRaw = $iniRaw -replace '(?m)^External\s*=.*', 'External=false'
        $iniRaw = $iniRaw -replace '(?m)^MfgUnlock\s*=.*', 'MfgUnlock=true'
        $iniRaw = $iniRaw -replace '(?m)^AmpereMfgUnlock\s*=.*', 'AmpereMfgUnlock=auto'
        $iniRaw = $iniRaw -replace '(?m)^AmpereMfgMode\s*=.*', 'AmpereMfgMode=External'
        $iniRaw = $iniRaw -replace '(?m)^AmpereMfgMaxFrames\s*=.*', "AmpereMfgMaxFrames=$maxFrames"
        $iniRaw = $iniRaw -replace '(?m)^SmoothMotion\s*=.*', 'SmoothMotion=false'
        # Disable OptiScaler upscaler/NGX hooks so sl.dlss_g calls native _nvngx + dlssg_sm86 directly
        $iniRaw = $iniRaw -replace '(?m)^EnableDlssInputs\s*=.*', 'EnableDlssInputs=false'
        $iniRaw = $iniRaw -replace '(?m)^EnableXeSSInputs\s*=.*', 'EnableXeSSInputs=false'
        $iniRaw = $iniRaw -replace '(?m)^EnableFsr2Inputs\s*=.*', 'EnableFsr2Inputs=false'
        $iniRaw = $iniRaw -replace '(?m)^EnableFsr3Inputs\s*=.*', 'EnableFsr3Inputs=false'
        $iniRaw = $iniRaw -replace '(?m)^EnableFfxInputs\s*=.*', 'EnableFfxInputs=false'
        $iniRaw = $iniRaw -replace '(?m)^UnlockGameNR\s*=.*', 'UnlockGameNR=false'
        if ($Multiplier -eq "dynamic") {
            $iniRaw = $iniRaw -replace '(?m)^OverrideForceDMFG\s*=.*', 'OverrideForceDMFG=true'
        }
        [System.IO.File]::WriteAllText($iniDst, $iniRaw, (New-Object System.Text.UTF8Encoding($false)))
    }
    Write-Host "[+] Option2: Staged OptiScaler + Streamline + dlssg_sm86 (Multiplier=$Multiplier)" -ForegroundColor Green
}

# 2. Force graphics backend + DXC (avoids FXC stack overflow) + NVSmooth30 OSD (Option1)
$env:WGPU_BACKEND = $Backend
if ($Mode -eq "Option1") {
    $env:SM86_ENABLE_OSD = "1"
} else {
    Remove-Item Env:SM86_ENABLE_OSD -ErrorAction SilentlyContinue
}
if ($Backend -eq "dx12" -and (Test-Path (Join-Path $releaseDir "dxcompiler.dll"))) {
    $env:WGPU_DX12_COMPILER = "dxc"
} else {
    Remove-Item Env:WGPU_DX12_COMPILER -ErrorAction SilentlyContinue
}

# 3. Build launch arguments
$argsList = @()
if ($GameDir) {
    $argsList += $GameDir
}
$argsList += @(
    "--enhanced=quality=$Quality",
    "--no-vsync",
    "--show-fps"
)
if ($Mode -eq "Option2" -and $Backend -eq "dx12") {
    $argsList += "--dlssg=$Multiplier"
}

if (Test-Path $HiresDir) {
    Write-Host "[+] Using high-res textures: $HiresDir" -ForegroundColor Green
    $argsList += @("--hires", $HiresDir)
} else {
    Write-Host "[i] No textures-hires folder found at $HiresDir (running with default textures)" -ForegroundColor Yellow
}

$outLog = Join-Path $openMcm2Dir "mm2_out.log"
$errLog = Join-Path $openMcm2Dir "mm2_err.log"

Write-Host "[*] Launching OpenMCM2 ($Mode / $Backend)..." -ForegroundColor Cyan
Write-Host "    Binary: $($exeItem.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')) | Stack: $stackInfo" -ForegroundColor Gray
Write-Host "    Logs: $outLog | $errLog" -ForegroundColor Gray
if ($Mode -eq "Option1") {
    Write-Host "    Make sure Smooth Motion is ON for mm2-viewer.exe in NVIDIA Profile Inspector." -ForegroundColor Gray
} else {
    Write-Host "    Option2 active: press Insert in-game for OptiScaler menu / MFG multiplier." -ForegroundColor Gray
}
Write-Host "    Make sure mm2-viewer.exe is set to High performance (your discrete NVIDIA GPU) in Windows Graphics settings." -ForegroundColor Gray

$proc = Start-Process -FilePath $exePath `
    -ArgumentList $argsList `
    -WorkingDirectory $openMcm2Dir `
    -RedirectStandardOutput $outLog `
    -RedirectStandardError $errLog `
    -Wait `
    -PassThru

if ($proc.ExitCode -ne 0) {
    $hex = ("0x{0:X8}" -f ($proc.ExitCode -band 0xFFFFFFFF))
    Write-Host ""
    Write-Host "[!] mm2-viewer.exe exited with code $($proc.ExitCode) ($hex)" -ForegroundColor Red
    Write-Host "    Binary: $($exeItem.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')) | Stack: $stackInfo | Backend: $Backend" -ForegroundColor Yellow
    if ($proc.ExitCode -eq -1073741571) {
        Write-Host "    Hint: 0xC00000FD = Stack Overflow. Rebuild mm2-viewer with .cargo/config.toml (--stack)." -ForegroundColor Yellow
    } elseif ($proc.ExitCode -eq -1073741511) {
        Write-Host "    Hint: 0xC0000139 = Entry Point Not Found (proxy DLL mismatch)." -ForegroundColor Yellow
    } elseif ($proc.ExitCode -eq -1073741819) {
        Write-Host "    Hint: 0xC0000005 = Access Violation (try .\run_fg.ps1 -NoNVSmooth to isolate proxy/driver crash)." -ForegroundColor Yellow
    }
    if (Test-Path $errLog) {
        Write-Host "--- mm2_err.log (last 30 lines) ---" -ForegroundColor DarkYellow
        Get-Content $errLog -Tail 30
    }
    Write-Host "=== Summary: Exit=$hex | Binary=$($exeItem.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')) | Stack: $stackInfo | Backend=$Backend ===" -ForegroundColor Cyan
} else {
    Write-Host "[+] mm2-viewer.exe exited cleanly (0)." -ForegroundColor Green
}
