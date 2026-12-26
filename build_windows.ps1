$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Fail($Message) {
    Write-Host "ERROR: $Message" -ForegroundColor Red
    exit 1
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Fail 'Install Rust stable MSVC first.' }

New-Item -Path tools -ItemType Directory -Force | Out-Null
New-Item -Path '.build_downloads' -ItemType Directory -Force | Out-Null

function DownloadArchive($url, $file) {
    if (-not (Test-Path $file)) {
        Write-Host "Downloading $url"
        Invoke-WebRequest -Uri $url -OutFile $file -MaximumRedirection 10
    }
}

if (-not ((Test-Path tools\ffmpeg.exe) -and (Test-Path tools\ffprobe.exe))) {
    Write-Host 'Downloading FFmpeg Essentials from gyan.dev...'
    $archive = '.build_downloads\ffmpeg-release-essentials.zip'
    DownloadArchive 'https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip' $archive
    $extract = '.build_downloads\ffmpeg_extract'
    Expand-Archive -Path $archive -DestinationPath $extract -Force
    foreach ($exe in @('ffmpeg.exe', 'ffprobe.exe', 'ffplay.exe')) {
        $found = Get-ChildItem $extract -Recurse -File -Filter $exe | Select-Object -First 1
        if ($found) { Copy-Item $found.FullName "tools\$exe" -Force }
    }
    if (-not ((Test-Path tools\ffmpeg.exe) -and (Test-Path tools\ffprobe.exe))) {
        Fail 'FFmpeg executables missing after extraction.'
    }
} else { Write-Host 'FFmpeg found.' }

if (-not (Test-Path tools\deno.exe)) {
    Write-Host 'Downloading Deno (YouTube JavaScript challenges)...'
    $archive = '.build_downloads\deno-windows.zip'
    DownloadArchive 'https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip' $archive
    $extract = '.build_downloads\deno_extract'
    Expand-Archive -Path $archive -DestinationPath $extract -Force
    $found = Get-ChildItem $extract -Recurse -File -Filter 'deno.exe' | Select-Object -First 1
    if (-not $found) { Fail 'Deno executable missing after extraction.' }
    Copy-Item $found.FullName 'tools\deno.exe' -Force
}
if (-not (Test-Path tools\yt-dlp.exe)) {
    $base = 'https://github.com/yt-dlp/yt-dlp/releases/latest/download'
    Invoke-WebRequest "$base/SHA2-256SUMS" -OutFile .build_downloads\sums.txt
    Invoke-WebRequest "$base/yt-dlp.exe" -OutFile .build_downloads\yt-dlp.exe
    $hash = (Get-FileHash .build_downloads\yt-dlp.exe -Algorithm SHA256).Hash
    if (-not ((Get-Content .build_downloads\sums.txt) -match "^$hash\s+yt-dlp.exe$")) { Fail 'yt-dlp checksum failed' }
    Copy-Item .build_downloads\yt-dlp.exe tools\yt-dlp.exe
}
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { Fail 'Rust build failed' }
$out = 'dist\StreamVault-2'
New-Item -ItemType Directory -Force "$out\tools" | Out-Null
Copy-Item target\release\streamvault.exe "$out\StreamVault.exe" -Force
foreach ($exe in 'yt-dlp','ffmpeg','ffprobe','deno') {
    Copy-Item "tools\$exe.exe" "$out\tools" -Force
}
Write-Host "Ready: $out\StreamVault.exe"
