# Generates frontend protocol types. With -Check, the generated dirs must match HEAD.
# ASCII only: Windows PowerShell 5.1 reads a BOM-less UTF-8 file as ANSI, and Chinese
# inside string literals then breaks the parser (comments survive, strings do not).
param([switch]$Check)

$ErrorActionPreference = "Stop"
$crate = Split-Path -Parent $PSScriptRoot      # wem-rs
$root = Split-Path -Parent $crate              # repo root, where git lives

Push-Location $crate
try {
    # Three generators write the same output dir: wem-layout owns the machine conventions
    # (default port), wem-knowledge owns the block type rule table, wem-protocol owns the wire
    # shapes. Each removes only its own files, so the order does not matter and none of them
    # can delete another's output.
    & cargo run -q -p wem-layout --bin gen-layout-ts -- `
        ..\wem-desktop\src\renderer\src\api\generated `
        ..\wem-vscode\src\webview-ui\generated
    if ($LASTEXITCODE -ne 0) { throw "gen-layout-ts failed (exit $LASTEXITCODE)" }

    & cargo run -q -p wem-knowledge --bin gen-block-rules-ts -- `
        ..\wem-desktop\src\renderer\src\api\generated `
        ..\wem-vscode\src\webview-ui\generated
    if ($LASTEXITCODE -ne 0) { throw "gen-block-rules-ts failed (exit $LASTEXITCODE)" }

    & cargo run -q -p wem-protocol --bin gen-ts -- `
        ..\wem-desktop\src\renderer\src\api\generated `
        ..\wem-vscode\src\webview-ui\generated
    if ($LASTEXITCODE -ne 0) { throw "gen-ts failed (exit $LASTEXITCODE)" }
}
finally {
    Pop-Location
}

if ($Check) {
    # Compare against HEAD, with repo-relative paths. The old version ran git inside
    # wem-rs with "..\wem-desktop\..." pathspecs, which matched no files, so it always passed.
    & git -C $root diff --exit-code HEAD -- `
        wem-desktop/src/renderer/src/api/generated `
        wem-vscode/src/webview-ui/generated
    if ($LASTEXITCODE -ne 0) {
        throw "generated types differ from HEAD: run scripts\gen-ts.ps1 and commit the result"
    }
}
