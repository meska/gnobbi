# Costruisce il pacchetto MSIX (non firmato: lo firma Microsoft in submission) dal
# binario release gia' compilato. Solo Windows: serve makeappx.exe del Windows SDK.
# Uso: powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\make-msix.ps1 -Version 1.2.3
#      (opzioni -Exe <percorso> -OutDir <dir> per usi fuori dalla CI)
# Produce: <OutDir>\Gnobbi-<Version>-windows-x64.msix e un eventuale report WACK accanto.
param(
    [Parameter(Mandatory = $true)][string]$Version,   # X.Y.Z oppure gia' a 4 parti X.Y.Z.W
    [string]$Exe = "target\release\gnobbi.exe",
    [string]$OutDir = "out"
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Push-Location $root
try {
    # Versione MSIX: sempre 4 parti numeriche.
    if ($Version -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') { throw "versione non numerica: $Version" }
    $pkgVersion = if (($Version -split '\.').Count -eq 4) { $Version } else { "$Version.0" }

    if (-not (Test-Path $Exe)) {
        throw "exe non trovato: $Exe (prima: cargo build --locked --release -p matrix-desktop --features windows-vault,stt-whisper,mt-local)"
    }

    $stage = Join-Path $root 'dist\msix-stage'
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    New-Item -ItemType Directory -Path (Join-Path $stage 'Assets') -Force | Out-Null

    Copy-Item $Exe (Join-Path $stage 'gnobbi.exe')
    # libwebrtc's own notices, for a build with calls.
    if ($env:LK_CUSTOM_WEBRTC) { Copy-Item (Join-Path $env:LK_CUSTOM_WEBRTC 'LICENSE.md') (Join-Path $stage 'LICENSE-libwebrtc.md') }
    # vcruntime app-local, come nello zip tester.
    foreach ($dll in 'vcruntime140.dll', 'vcruntime140_1.dll') {
        $src = "C:\Windows\System32\$dll"
        if (Test-Path $src) { Copy-Item $src $stage }
    }

    # Icone Store generate dalla sorgente 512 (nessuna grafica nuova).
    Add-Type -AssemblyName System.Drawing
    $srcImg = [System.Drawing.Image]::FromFile((Join-Path $root 'packaging\store\play-512.png'))
    function Save-Icon([int]$w, [int]$h, [string]$name) {
        $bmp = New-Object System.Drawing.Bitmap $w, $h
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.Clear([System.Drawing.Color]::Transparent)
        $side = [Math]::Min($w, $h)
        $g.DrawImage($srcImg, [int](($w - $side) / 2), [int](($h - $side) / 2), $side, $side)
        $bmp.Save((Join-Path $stage "Assets\$name"), [System.Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bmp.Dispose()
    }
    foreach ($s in @(1, 2)) {  # scale 100% e 200%
        Save-Icon (44 * $s) (44 * $s) "Square44x44Logo.scale-$($s * 100).png"
        Save-Icon (150 * $s) (150 * $s) "Square150x150Logo.scale-$($s * 100).png"
        Save-Icon (50 * $s) (50 * $s) "StoreLogo.scale-$($s * 100).png"
    }
    Save-Icon 310 150 'Wide310x150Logo.png'
    Save-Icon 620 300 'SplashScreen.png'
    $srcImg.Dispose()
    # Il manifest punta ai nomi base: copia della scala 100 come fallback senza qualificatore.
    foreach ($n in 'Square44x44Logo', 'Square150x150Logo', 'StoreLogo') {
        Copy-Item (Join-Path $stage "Assets\$n.scale-100.png") (Join-Path $stage "Assets\$n.png")
    }

    $manifest = (Get-Content packaging\windows\AppxManifest.xml -Raw) -replace '__VERSION__', $pkgVersion
    [IO.File]::WriteAllText((Join-Path $stage 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

    $makeappx = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe' -ErrorAction SilentlyContinue |
        Sort-Object { [version]($_.FullName -replace '.*\\(\d+\.\d+\.\d+\.\d+)\\.*', '$1') } -Descending |
        Select-Object -First 1 -ExpandProperty FullName
    if (-not $makeappx) { $makeappx = (Get-Command makeappx.exe -ErrorAction SilentlyContinue).Source }
    if (-not $makeappx) { throw 'makeappx.exe non trovato: installare il Windows SDK' }
    Write-Output "makeappx: $makeappx"

    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    $msix = Join-Path (Resolve-Path $OutDir).Path "Gnobbi-$Version-windows-x64.msix"
    if (Test-Path $msix) { Remove-Item $msix -Force }
    & $makeappx pack /d $stage /p $msix /o | Write-Output
    if ($LASTEXITCODE -ne 0) { throw "makeappx pack fallito ($LASTEXITCODE)" }
    Remove-Item $stage -Recurse -Force
    Write-Output "MSIX: $msix"

    # WACK: gira solo se il runner puo' installare il pacchetto (non firmato -> di norma no).
    $appcert = 'C:\Program Files (x86)\Windows Kits\10\App Certification Kit\appcert.exe'
    $wackNote = "$msix.wack.txt"
    if (Test-Path $appcert) {
        try {
            $reportDir = "$msix.wack"
            & $appcert test -apptype desktop -setup $msix -reportout $reportDir | Write-Output
            if ($LASTEXITCODE -eq 0) { "WACK eseguito, report in $reportDir" | Out-File $wackNote }
            else { throw "appcert exit $LASTEXITCODE" }
        } catch {
            "WACK disponibile ma il pacchetto non firmato non si installa sul runner ($($_.Exception.Message)). Validazione WACK rimandata alla submission Partner Center." | Out-File $wackNote
            Write-Warning "WACK non eseguito: installazione del pacchetto non firmato rifiutata."
        }
    } else {
        'Windows App Certification Kit non presente sul runner: validazione WACK rimandata alla submission Partner Center.' | Out-File $wackNote
        Write-Warning 'appcert.exe non trovato: WACK saltato.'
    }
    Write-Output "WACK note: $wackNote"
} finally {
    Pop-Location
}
