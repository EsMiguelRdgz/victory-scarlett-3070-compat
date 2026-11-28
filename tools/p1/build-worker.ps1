#requires -Version 7.0
# P1: builds the worker (the victory-gpu lib test binary with the
# `diagnostics` feature, which the validation pass needs for the Debug
# Layer) from a clean, committed tree, copies it to a fixed path, and prints
# its SHA-256 for the operator's approval.
#
#   pwsh -NoProfile -File tools/p1/build-worker.ps1
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Push-Location $root
try {
    $dirty = git status --porcelain --untracked-files=no
    if ($dirty) { throw "The worker is built from committed source only; the tree has changes:`n$dirty" }
    $head = git rev-parse HEAD
    $tree = git rev-parse 'HEAD^{tree}'
    $artifacts = cargo +1.98.1 test --locked -p victory-gpu --lib --features diagnostics --no-run --target-dir target/p1 --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Worker compilation failed' }
    $exe = @($artifacts | ConvertFrom-Json | Where-Object { $_.target.name -eq 'victory_gpu' -and $_.profile.test -and $_.executable })
    if ($exe.Count -ne 1) { throw "Expected exactly one victory_gpu test binary, found $($exe.Count)" }
    $dir = New-Item -ItemType Directory -Force (Join-Path $root 'target/p1-worker')
    $dest = Join-Path $dir "victory_gpu-p1-$($head.Substring(0, 12)).exe"
    Copy-Item -LiteralPath $exe[0].executable -Destination $dest -Force
    $sha = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
    $built = [ordered]@{ source = $head; tree = $tree; features = 'diagnostics'; profile = 'test (debug)'; toolchain = '1.98.1'; worker = $dest; sha256 = $sha; bytes = (Get-Item $dest).Length }
    $built | ConvertTo-Json | Set-Content -LiteralPath "$dest.json"
    $built | Format-List | Out-String | Write-Host
} finally { Pop-Location }
