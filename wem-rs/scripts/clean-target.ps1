# Delete stale build artifacts under target/ that cargo never garbage-collects.
# Cargo keeps every hashed binary/PDB from every rebuild; on this repo deps/ holds
# 200+ .exe and 239 .pdb (tens of GB) left over from earlier builds.
#
# Usage:
#   powershell -File scripts\clean-target.ps1              # older than 1 day
#   powershell -File scripts\clean-target.ps1 -Days 7
#   powershell -File scripts\clean-target.ps1 -WhatIf       # only report
#
# Keep -Days >= 1: the newest artifact of each crate must survive so cargo does
# not rebuild everything on the next `cargo build`.

param(
    [int]$Days = 1,
    [switch]$WhatIf
)

$root = Join-Path $PSScriptRoot '..\target'
if (-not (Test-Path $root)) {
    Write-Host "no target dir at $root"
    exit 0
}

$cutoff = (Get-Date).AddDays(-$Days)
$exts = @('.exe', '.pdb', '.rlib', '.rmeta', '.o', '.d', '.lib', '.exp')
$freed = 0
$count = 0

foreach ($sub in @('debug\deps', 'release\deps')) {
    $dir = Join-Path $root $sub
    if (-not (Test-Path $dir)) { continue }
    Get-ChildItem $dir -File | Where-Object {
        ($exts -contains $_.Extension) -and ($_.LastWriteTime -lt $cutoff)
    } | ForEach-Object {
        $freed += $_.Length
        $count++
        if (-not $WhatIf) {
            # a running test binary cannot be removed; skip it quietly
            Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue
        }
    }
}

# incremental compilation cache is disposable by design (rebuilds on next build)
$inc = Join-Path $root 'debug\incremental'
if ((Test-Path $inc) -and (-not $WhatIf)) {
    $size = (Get-ChildItem $inc -Recurse -File -ErrorAction SilentlyContinue |
        Measure-Object Length -Sum).Sum
    if ($size) { $freed += $size }
    Remove-Item $inc -Recurse -Force -ErrorAction SilentlyContinue
}

$mb = [Math]::Round($freed / 1MB, 0)
Write-Host ("{0} files older than {1} day(s), {2} MB{3}" -f $count, $Days, $mb, $(if ($WhatIf) { ' (dry run)' } else { '' }))
