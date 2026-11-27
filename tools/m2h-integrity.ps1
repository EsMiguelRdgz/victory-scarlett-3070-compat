# Embedded in the worker. Inspect the named worker process and the files backing its loaded modules.
$ErrorActionPreference='Stop'
$proc=Get-Process -Id ([int]$env:M2H_WORKER_PID)
function Hash-File($path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash }
if ($env:M2H_CHECK_PHYSICAL -eq '1') {
    # Read and hash the same locked bytes before parsing the approved WARP receipt.
    $stream=[IO.File]::Open($env:M2H_RECEIPT,'Open','Read','Read')
    try {
        $digest=(Get-FileHash -InputStream $stream).Hash
        if ($digest -ne $env:M2H_RECEIPT_SHA256) {throw 'WARP receipt digest mismatch'}
        $stream.Position=0
        $reader=[IO.StreamReader]::new($stream)
        $pass=$reader.ReadToEnd() | ConvertFrom-Json
    } finally {$stream.Dispose()}
    if ($pass.schema -ne 1 -or $pass.mode -cne 'warp' -or $pass.caseCount -ne 7 -or
        $pass.worker -ne (Hash-File $proc.Path) -or $pass.worker -ne $env:M2H_APPROVED_WORKER) {throw 'Missing matching successful WARP validation'}
    $dir=Split-Path -Parent $env:M2H_RECEIPT
    foreach ($pair in @(@('worker.log',$pass.logHash),@('harness.log',$pass.harnessHash))) {
        if ((Hash-File (Join-Path $dir $pair[0])) -ne $pair[1]) {throw 'WARP validation evidence changed'}
    }
    foreach ($entry in $pass.modules) {
        if ((Hash-File $entry.path) -ne $entry.hash) {throw "WARP dependency changed: $($entry.name)"}
    }
    $validator=@($pass.modules | Where-Object name -eq 'dxil.dll')
    if ($validator.Count -ne 1 -or $validator[0].path -ne $env:M2H_VALIDATOR_PATH) {throw 'Selected validator differs from approved WARP path'}
    if ($env:M2H_CHECK_STAGE -eq 'receipt') {Write-Output 'WARP_RECEIPT_VERIFIED'; exit 0}
}
$modules=@(foreach ($m in $proc.Modules) {
    $name=$m.ModuleName.ToLowerInvariant()
    if ($name -notmatch '^(dxil|dxcompiler|d3dcompiler_\d+|d3d12(core)?|dxgi|d3d10warp|nvwgf2umx|nvldumdx)\.dll$') {continue}
    $hash=Hash-File $m.FileName
    if ($env:M2H_CHECK_PHYSICAL -eq '1') {
        $validated=@($pass.modules | Where-Object name -eq $name)
        if ($validated.Count -eq 1) {
            if ($validated[0].hash -ne $hash -or $validated[0].path -ne $m.FileName) {throw "Unexpected loaded dependency: $name"}
        } elseif ($name -in 'nvwgf2umx.dll','nvldumdx.dll') {
            $sig=Get-AuthenticodeSignature -LiteralPath $m.FileName
            if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'NVIDIA|Microsoft Windows Hardware Compatibility') {throw "Unverified driver module: $name"}
        } else {throw "Loaded dependency absent from WARP manifest: $name"}
    }
    [pscustomobject]@{name=$name;path=$m.FileName;hash=$hash}
})
foreach ($required in 'dxil.dll','dxgi.dll','d3d12.dll') {
    if ($required -notin $modules.name) {throw "Missing loaded module $required"}
}
Write-Output ('M2H_MODULES '+(ConvertTo-Json -InputObject @($modules | Sort-Object name) -Compress))
