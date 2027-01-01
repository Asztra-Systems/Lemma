# Builds the Lemma that another program brings along, see docs\protocol.md.
#
#   packaging\windows\host.ps1 -Python <archive> -Sat <folder> -Out <new folder> [-KeyOnly] [-Package <folder>]
#
# -Python and -Sat are what exec\package.ps1 takes. -Package is a folder that it has made before, and then nothing is compiled.
# What is in the new folder goes as it is to `tools\lemma` of that program, or wherever it likes, as long as it stays together.
# manifest.json says what this is and has the SHA-256 of every other file. lemma.exe itself does not read it. Nothing is signed.
param(
    [string] $Python,
    [string] $Sat,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Package,
    [switch] $KeyOnly
)
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot)
. (Join-Path $root 'exec\list.ps1')
if (Test-Path -LiteralPath $Out) { throw 'The folder has to be a new one.' }
if ($Package) {
    Copy-Item -Recurse -LiteralPath (Resolve-Path -LiteralPath $Package).Path $Out
} else {
    & (Join-Path $root 'exec\package.ps1') -Python $Python -Sat $Sat -Out $Out -KeyOnly:$KeyOnly | Out-Host
}
$out = (Resolve-Path -LiteralPath $Out).Path.TrimEnd('\')
$program = Join-Path $out 'lemma.exe'
# It is asked itself, in a folder where nobody has ever been, so that this cannot say anything else than what it is.
$before = $env:LEMMA_HOME
$scratch = Join-Path ([IO.Path]::GetTempPath()) "lemma-host-$([guid]::NewGuid().ToString('n'))"
New-Item -ItemType Directory $scratch | Out-Null
try {
    $env:LEMMA_HOME = $scratch
    $hello = '{"v":1,"op":"hello","id":"h1","capabilities":["durable","recovery","services","computation","evidence","tools"],"requires":["computation"]}'
    $lines = @(($hello, '{"v":1,"op":"services","id":"s1"}', '{"v":1,"op":"shutdown","id":"q1"}' -join "`n") |
        & $program serve --stdio --profile packaging | ForEach-Object { $_ | ConvertFrom-Json })
    if ($LASTEXITCODE -ne 0) { throw 'Lemma has not ended as it should.' }
    $services = $lines | Where-Object { $_.event -eq 'services' }
} finally {
    $env:LEMMA_HOME = $before
    Remove-Item -Recurse -Force -LiteralPath $scratch
}
if ($services.computation.state -ne 'ready') { throw "No program can run with this: $($services.computation.code)" }
if ($services.build.chatgpt -eq [bool] $KeyOnly) { throw 'This is the other one of the two builds.' }
$files = (Get-List $out).TrimEnd("`n") -split "`n" | ForEach-Object {
    $sum, $bytes, $name = $_ -split ' ', 3
    [ordered]@{ name = $name; bytes = [long] $bytes; sha256 = $sum }
}
$sum = { param($name) Get-Sum (Join-Path $out $name) }
$manifest = [ordered]@{
    product = 'Lemma for other programs'
    variant = if ($KeyOnly) { 'key-only' } else { 'full' }
    version = $services.lemma
    revision = $services.revision
    platform = 'x86_64-pc-windows-msvc'
    signed = $false
    protocol = $services.protocol
    state_formats = $services.state_formats
    start = 'lemma.exe serve --stdio --profile NAME [--provider openai|anthropic]'
    # lemma.exe starts nothing but these, and only with these hashes.
    parts = [ordered]@{
        helper = & $sum 'exec\lemma-exec.exe'; python = & $sum 'python\runtime.txt'; solver = & $sum 'sat\sat.txt'
    }
    on_demand = 'cpp', 'lean', 'mathlib', 'packages from pypi.org'
    notices = @($files | Where-Object { $_.name -match '(NOTICES|LICENSE)[^/]*$' } | ForEach-Object { $_.name })
    files = @($files)
}
[IO.File]::WriteAllText((Join-Path $out 'manifest.json'), ($manifest | ConvertTo-Json -Depth 5) + "`n")
'{0} {1} files, {2:n0} bytes, lemma.exe {3}' -f $manifest.variant, $files.Count, ($files | ForEach-Object { $_.bytes } | Measure-Object -Sum).Sum, (& $sum 'lemma.exe')
