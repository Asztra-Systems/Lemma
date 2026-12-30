# Builds the Lemma that can compute: lemma.exe, its helper and its Python, in a new folder.
#
#   exec\package.ps1 -Python <the archive named below> -Out <new folder> [-KeyOnly] [-Profile release|dev]
#
# The three belong together. lemma.exe contains the SHA-256 of the helper and of the list of all files of Python, and it starts
# nothing else. So they are built in this order, and a part of another build does not work with it. Cargo would give both
# programs the same features, and then lemma.exe would contain the SDK of the sandbox, so there are two calls of it.
param(
    [Parameter(Mandatory)] [string] $Python,
    [Parameter(Mandatory)] [string] $Out,
    [switch] $KeyOnly,
    [ValidateSet('release', 'dev')] [string] $Profile = 'release'
)
$ErrorActionPreference = 'Stop'

# https://github.com/astral-sh/python-build-standalone/releases/download/20261215/ and this name.
$name = 'cpython-3.14.11+20261215-x86_64-pc-windows-msvc-install_only_stripped.tar.gz'
$known = '2f672c11688b2da2978d8cdad544ae6b8260e015a913f0890b57855da0d7a69d'
# What only installs, shows windows or tests Python itself. None of it can work in the sandbox.
$unused = 'include', 'libs', 'Scripts', 'tcl', 'pythonw.exe', 'Lib\ensurepip', 'Lib\idlelib', 'Lib\site-packages', 'Lib\test',
    'Lib\tkinter', 'Lib\turtledemo', 'Lib\turtle.py', 'Lib\venv', 'DLLs\_test*.pyd', 'DLLs\_ctypes_test.pyd', 'DLLs\xxlimited*.pyd', 'DLLs\winsound.pyd',
    'DLLs\_tkinter.pyd', 'DLLs\tcl*.dll', 'DLLs\libtommath.dll', 'DLLs\zlib1.dll'

function Get-Sum([string] $path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }
function Invoke-Cargo([string[]] $words) {
    & cargo @words
    if ($LASTEXITCODE -ne 0) { throw 'Cargo has failed.' }
}

if ((Get-Sum $Python) -ne $known) { throw "This is not $name." }
if (Test-Path -LiteralPath $Out) { throw 'The folder has to be a new one.' }
$out = (New-Item -ItemType Directory $Out).FullName
$archive = (Resolve-Path -LiteralPath $Python).Path
$source = Split-Path $PSScriptRoot
$triple = 'x86_64-pc-windows-msvc'
$names = 'LEMMA_EXEC_SHA256', 'LEMMA_RUNTIME_SHA256', 'CARGO_ENCODED_RUSTFLAGS', 'CFLAGS_x86_64_pc_windows_msvc',
    'CC_SHELL_ESCAPED_FLAGS'
$before = $names | ForEach-Object { [Environment]::GetEnvironmentVariable($_) }
Push-Location $source   # Cargo reads .cargo\config.toml from here, and the helper does not build without that
try {
    # A place that no other build uses, so nothing of another one can get in here.
    $target = Join-Path (& cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).target_directory 'package'
    $from = Join-Path $target "$triple\$(if ($Profile -eq 'dev') { 'debug' } else { $Profile })"
    foreach ($name in 'lemma.exe', 'lemma-exec.exe') {
        $old = Join-Path $from $name
        if (Test-Path -LiteralPath $old) { Remove-Item -Force -LiteralPath $old }
    }
    $where = '--locked', '--target-dir', $target, '--target', $triple, '--profile', $Profile
    # Not every Windows has the Visual C++ runtime. And nobody has to know where this was built, or by whom: a path of a source
    # file ends up in the program wherever something can fail. AWS-LC calls some of its files by their short names.
    $registry = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $short = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($registry).ShortPath
    # /Brepro: the same source gives the same file, without the time of day in it.
    $flags = '-Ctarget-feature=+crt-static', '-Clink-arg=/Brepro', "--remap-path-prefix=$registry=cargo", "--remap-path-prefix=$source=lemma"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char] 0x1f
    $env:CFLAGS_x86_64_pc_windows_msvc = "'/d1trimfile:$registry\' '/d1trimfile:$short\'"
    $env:CC_SHELL_ESCAPED_FLAGS = '1'

    & "$env:SystemRoot\System32\tar.exe" -xf $archive -C $out
    if ($LASTEXITCODE -ne 0) { throw 'The archive could not be read.' }
    $runtime = Join-Path $out 'python'
    foreach ($part in $unused) {
        $path = Join-Path $runtime $part
        if (Test-Path -Path $path) { Remove-Item -Recurse -Force -Path $path }
    }
    Get-ChildItem -Recurse -Force -Directory -Filter __pycache__ $runtime | Remove-Item -Recurse -Force
    # The archive has only a part of the terms of what is inside Python.
    Copy-Item -LiteralPath 'exec\PYTHON-NOTICES.txt' (Join-Path $runtime 'THIRD-PARTY-NOTICES.txt')
    # In the same order wherever this runs.
    $files = [string[]] (Get-ChildItem -Recurse -Force -File $runtime | ForEach-Object { $_.FullName })
    [Array]::Sort($files, [StringComparer]::Ordinal)
    $lines = $files | ForEach-Object {
        '{0} {1} {2}' -f (Get-Sum $_), (Get-Item -Force -LiteralPath $_).Length, $_.Substring($runtime.Length + 1).Replace('\', '/')
    }
    [IO.File]::WriteAllText((Join-Path $runtime 'runtime.txt'), ($lines -join "`n") + "`n")

    Invoke-Cargo (@('build') + $where + @('-p', 'lemma-exec', '--features', 'mxc', '--bin', 'lemma-exec'))
    $beside = (New-Item -ItemType Directory (Join-Path $out 'exec')).FullName
    $helper = Join-Path $beside 'lemma-exec.exe'
    Copy-Item -LiteralPath (Join-Path $from 'lemma-exec.exe') $helper

    $env:LEMMA_EXEC_SHA256 = Get-Sum $helper
    $env:LEMMA_RUNTIME_SHA256 = Get-Sum (Join-Path $runtime 'runtime.txt')
    $words = @('build') + $where + @('-p', 'lemma', '--bin', 'lemma')
    if ($KeyOnly) { $words += '--no-default-features' }
    Invoke-Cargo $words
    foreach ($program in 'lemma.exe', 'lemma-exec.exe') {
        $inside = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Join-Path $from $program)))
        foreach ($sum in $env:LEMMA_EXEC_SHA256, $env:LEMMA_RUNTIME_SHA256) {
            if ($program -eq 'lemma.exe' -and -not $inside.Contains($sum)) { throw 'lemma.exe does not know its other parts.' }
        }
        # Narrow and wide, with either slash.
        $plain = $inside.Replace([string] [char] 0, '').Replace('/', '\')
        foreach ($place in $env:USERPROFILE, $registry, $short, $source) {
            if ($Profile -eq 'release' -and $plain.IndexOf($place, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "$program contains the name of a folder on this computer."
            }
        }
    }
    Copy-Item -LiteralPath (Join-Path $from 'lemma.exe') $out
    'LICENSE', 'THIRD-PARTY-NOTICES.txt' | ForEach-Object { Copy-Item -LiteralPath $_ $out }
    Copy-Item -LiteralPath 'exec\THIRD-PARTY-NOTICES.txt' $beside
    [ordered]@{ helper = $env:LEMMA_EXEC_SHA256; runtime = $env:LEMMA_RUNTIME_SHA256 } | ConvertTo-Json -Compress
} finally {
    for ($i = 0; $i -lt $names.Count; $i++) { [Environment]::SetEnvironmentVariable($names[$i], $before[$i]) }
    Pop-Location
}
