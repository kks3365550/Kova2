# K12 로컬 릴리스: 빌드 -> 압축 -> 서명 -> 설치 파일 -> 체크섬 (-Publish 를 주면 GitHub 릴리스 게시까지)
# 사용: pwsh/powershell -File installer\release_local.ps1 -Tag v3.19.14 [-Publish]
# 서명 개인키는 옮기거나 복사하지 않고 -KeyPath 위치에서 그대로 읽는다.
param(
  [Parameter(Mandatory = $true)][string]$Tag,
  [string]$KeyPath = "D:\KovaKeys_Backup\release_kova2_priv.pem",
  [string]$TargetDir = "",
  [switch]$Publish
)
$ErrorActionPreference = "Stop"
if ($Tag -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+$') { throw "Invalid tag: $Tag" }
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $root
if (-not (Test-Path $KeyPath)) { throw "Signing key not found: $KeyPath" }
if ($TargetDir) { $env:CARGO_TARGET_DIR = $TargetDir }
$tgt = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }

# 버전 일치 검사: 태그와 Kova2.iss, kova-app Cargo.toml
$ver = $Tag.TrimStart('v')
if ((Get-Content installer/Kova2.iss -Raw) -notmatch ('#define MyAppVersion\s+"' + [regex]::Escape($ver) + '"')) { throw "Kova2.iss MyAppVersion != $ver" }
if ((Get-Content crates/kova-app/Cargo.toml -Raw) -notmatch ('(?m)^version\s*=\s*"' + [regex]::Escape($ver) + '"')) { throw "kova-app Cargo.toml version != $ver" }

$sw = [Diagnostics.Stopwatch]::StartNew()
cargo fmt --all -- --check; if ($LASTEXITCODE -ne 0) { throw "fmt failed" }
cargo build --release -p kova-app -p kova-service -p kova-pe --locked; if ($LASTEXITCODE -ne 0) { throw "build failed" }
Write-Host ("build done: {0:n0}s" -f $sw.Elapsed.TotalSeconds)

$dist = Join-Path $root "dist"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force $dist | Out-Null
$stage = Join-Path $dist ("stage_" + $Tag)
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($bin in @("kova-app.exe", "kova-service.exe", "kova-pe.exe")) {
  $src = Join-Path $tgt ("release\" + $bin)
  if (-not (Test-Path $src)) { throw "Missing build output: $src" }
  Copy-Item $src $stage
}
Copy-Item "installer/make_pe.ps1" $stage
$zip = Join-Path $dist ("release_" + $Tag + ".zip")
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Remove-Item -Recurse -Force $stage

cargo run --release --locked -q -p kova-core --example sign_release -- sign $zip $KeyPath $Tag
if ($LASTEXITCODE -ne 0) { throw "signing failed" }
# 서명이 저장소의 공개키로 검증되는지 확인한다(키가 어긋나면 여기서 멈춘다)
cargo run --release --locked -q -p kova-core --example sign_release -- verify $zip "crates/kova-core/keys/release_ed25519_kova2.pub" $Tag
if ($LASTEXITCODE -ne 0) { throw "signature verify failed" }

# Kova2.iss 는 ..\target\release 를 고정으로 읽으므로, 다른 target 폴더를 썼다면 그곳으로 복사해 둔다
$issSrc = Join-Path $root "target\release"
if ((Resolve-Path $tgt).Path -ne (Resolve-Path (Join-Path $root "target") -ErrorAction SilentlyContinue).Path) {
  New-Item -ItemType Directory -Force $issSrc | Out-Null
  foreach ($bin in @("kova-app.exe", "kova-service.exe", "kova-pe.exe")) { Copy-Item (Join-Path $tgt ("release\" + $bin)) $issSrc -Force }
}

$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "ISCC.exe not found (Inno Setup 6)" }
& $iscc /Q "installer/Kova2.iss"; if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
$setup = Join-Path $dist ("Kova2_Setup_" + $Tag + ".exe")
if (-not (Test-Path $setup)) { throw "Installer not found: $setup" }
& powershell -NoProfile -ExecutionPolicy Bypass -File "installer/make_checksums.ps1" -DistDir $dist -Out (Join-Path $dist "SHA256SUMS.txt")
if ($LASTEXITCODE -ne 0) { throw "make_checksums failed" }
Write-Host ("all done: {0:n0}s" -f $sw.Elapsed.TotalSeconds)
Get-ChildItem $dist | ForEach-Object { "{0}  {1:n0} bytes" -f $_.Name, $_.Length }

if ($Publish) {
  $files = Get-ChildItem $dist -File | ForEach-Object { $_.FullName }
  gh release create $Tag @files --title $Tag --generate-notes --target (git rev-parse HEAD) --repo kks3365550/Kova2
  if ($LASTEXITCODE -ne 0) { throw "gh release create failed" }
} else {
  Write-Host "(not published: add -Publish to run gh release create)"
}
