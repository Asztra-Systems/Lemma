# Builds the Lemma that can compute: lemma.exe, its helper and its Python, in a new folder.
#
#   exec\package.ps1 -Python <the archive named below> -Out <new folder> [-Sat <folder>] [-KeyOnly]
#       [-Profile release|dev] [-Sign <script>]
#
# The three belong together. lemma.exe contains the SHA-256 of the helper and of the list of all files of Python, and it starts
# nothing else. So they are built in this order, and a part of another build does not work with it. Cargo would give both
# programs the same features, and then lemma.exe would contain the SDK of the sandbox, so there are two calls of it.
#
# -Sat is a folder that sat.ps1 has made. It belongs to them in the same way. Without it lemma.exe has no solver for
# formulas.
#
# -Sign signs what is built here, see sign.ps1. A signature changes a file, so each of them is signed before its SHA-256 goes into
# another one, and lemma.exe comes last. What is built is compared with what is known before that.
param(
    [Parameter(Mandatory)] [string] $Python,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Sat,
    [string] $Sign,
    [switch] $KeyOnly,
    [ValidateSet('release', 'dev')] [string] $Profile = 'release'
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'list.ps1')
. (Join-Path $PSScriptRoot 'sign.ps1')

# https://github.com/astral-sh/python-build-standalone/releases/download/20261215/ and this name.
$name = 'cpython-3.14.11+20261215-x86_64-pc-windows-msvc-install_only_stripped.tar.gz'
$known = '2f672c11688b2da2978d8cdad544ae6b8260e015a913f0890b57855da0d7a69d'
# What only installs, shows windows or tests Python itself. None of it can work in the sandbox.
$unused = 'include', 'libs', 'Scripts', 'tcl', 'pythonw.exe', 'Lib\ensurepip', 'Lib\idlelib', 'Lib\site-packages', 'Lib\test',
    'Lib\tkinter', 'Lib\turtledemo', 'Lib\turtle.py', 'Lib\venv', 'DLLs\_test*.pyd', 'DLLs\_ctypes_test.pyd', 'DLLs\xxlimited*.pyd', 'DLLs\winsound.pyd',
    'DLLs\_tkinter.pyd', 'DLLs\tcl*.dll', 'DLLs\libtommath.dll', 'DLLs\zlib1.dll'
# It asks Windows Management about this computer. In the sandbox that ends the whole program instead of failing, and Python has
# another way for whoever only wants to know the version of Windows.
$unused += 'DLLs\_wmi.pyd'
# ctypes needs one function of ole32.dll, for the text of an error of COM. ole32.dll shows windows, so it does not load in the
# sandbox, and nor would ctypes. It has no such function itself: it passes the call on to the library named here, which is there.
$ctypes = @{
    Before = '7722a32353b74d4475f9100136d4fec2496ba9e42924320057b9ac5f73d5fbae'; After = '1ef9fd282fcf9919ad639a84903a6a5015b6292485ce4f136521a2beb1208f28'
    From = 'ole32.dll'; To = 'api-ms-win-core-com-l1-1-0.dll'
}

# Has a program take the functions that it wants from one library from another one. Only this name in it changes: the new one goes
# to the unused end of its read-only data.
function Set-Library([string] $path, [string] $from, [string] $to) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $number = { param($at) [BitConverter]::ToUInt32($bytes, $at) }
    $write = { param($at, $value) [BitConverter]::GetBytes([uint32] $value).CopyTo($bytes, $at) }
    $header = & $number 60
    $sections = $header + 24 + [BitConverter]::ToUInt16($bytes, $header + 20)
    # Its name and size, where it is in memory, and where in the file.
    $data = (0..([BitConverter]::ToUInt16($bytes, $header + 6) - 1)) | ForEach-Object { $sections + 40 * $_ } |
        Where-Object { [Text.Encoding]::ASCII.GetString($bytes, $_, 8).TrimEnd([char] 0) -eq '.rdata' }
    $size, $memory, $room, $file = 8, 12, 16, 20 | ForEach-Object { & $number ($data + $_) }
    $end = [int] [Math]::Ceiling($size / 8) * 8
    $name = [Text.Encoding]::ASCII.GetBytes("$to`0")
    if ($end + $name.Length -gt $room) { throw 'There is no room for the name.' }
    if ($bytes[($file + $size)..($file + $room - 1)] -ne 0) { throw 'Something is where the name would go.' }
    $found = 0
    for ($at = (& $number ($header + 144)) - $memory + $file; & $number ($at + 12); $at += 20) {
        $text = (& $number ($at + 12)) - $memory + $file
        if ([Text.Encoding]::ASCII.GetString($bytes, $text, $from.Length + 1) -eq "$from`0") {
            $name.CopyTo($bytes, $file + $end)
            & $write ($at + 12) ($memory + $end)
            & $write ($data + 8) ($end + $name.Length)
            $found++
        }
    }
    if ($found -ne 1) { throw "It takes functions from $from $found times, not once." }
    [IO.File]::WriteAllBytes($path, $bytes)
}
function Invoke-Cargo([string[]] $words) {
    & cargo @words
    if ($LASTEXITCODE -ne 0) { throw 'Cargo has failed.' }
}
function Assert-Sat([string] $folder) {
    $list = Get-List $folder
    if ($list -cne [IO.File]::ReadAllText("$PSScriptRoot\sat\sat.txt")) { throw "This is not what sat.ps1 makes:`n$list" }
}

if ((Get-Sum $Python) -ne $known) { throw "This is not $name." }
if ($Sat) {
    $Sat = (Resolve-Path -LiteralPath $Sat).Path.TrimEnd('\')
    Assert-Sat $Sat
}
if ($Sign) { $Sign = (Resolve-Path -LiteralPath $Sign).Path }
if (Test-Path -LiteralPath $Out) { throw 'The folder has to be a new one.' }
$out = (New-Item -ItemType Directory $Out).FullName
$archive = (Resolve-Path -LiteralPath $Python).Path
$source = Split-Path $PSScriptRoot
$triple = 'x86_64-pc-windows-msvc'
$names = 'LEMMA_EXEC_SHA256', 'LEMMA_RUNTIME_SHA256', 'LEMMA_SAT_SHA256', 'LEMMA_SOURCE_REVISION', 'CARGO_ENCODED_RUSTFLAGS',
    'CFLAGS_x86_64_pc_windows_msvc', 'CC_SHELL_ESCAPED_FLAGS'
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
    # It chooses the versions of the packages that a program wants, see src\compute\packages.rs.
    Move-Item (Join-Path $runtime 'Lib\ensurepip\_bundled\pip-*-py3-none-any.whl') (Join-Path $runtime 'pip.whl')
    foreach ($part in $unused) {
        $path = Join-Path $runtime $part
        if (Test-Path -Path $path) { Remove-Item -Recurse -Force -Path $path }
    }
    Get-ChildItem -Recurse -Force -Directory -Filter __pycache__ $runtime | Remove-Item -Recurse -Force
    $changed = Join-Path $runtime 'DLLs\_ctypes.pyd'
    if ((Get-Sum $changed) -ne $ctypes.Before) { throw 'This is not the _ctypes.pyd that this change is for.' }
    Set-Library $changed $ctypes.From $ctypes.To
    if ((Get-Sum $changed) -ne $ctypes.After) { throw 'The change of _ctypes.pyd did not come out as it should.' }
    Copy-Item -LiteralPath 'exec\sitecustomize.py' (Join-Path $runtime 'Lib')
    # One library under four names, see exec\windowless.rs. It has no path and no time in it.
    $windowless = (New-Item -ItemType Directory (Join-Path $runtime 'windowless')).FullName
    $built = Join-Path $windowless 'user32.dll'
    $words = '--edition=2024', '--crate-type=cdylib', '--crate-name=windowless', "--target=$triple", '-Cpanic=abort',
        '-Copt-level=s', '-Cstrip=symbols', '-Clink-arg=/NOENTRY', '-Clink-arg=/NODEFAULTLIB', '-Clink-arg=/Brepro',
        '-Clink-arg=/DEBUG:NONE', '-o', $built, 'exec\windowless.rs'
    & rustc @words
    if ($LASTEXITCODE -ne 0) { throw 'The library without windows could not be built.' }
    Get-ChildItem -File -LiteralPath $windowless | Where-Object Name -ne 'user32.dll' | Remove-Item -Force
    if ($Sign) { Invoke-Sign $Sign $built }
    'gdi32', 'shell32', 'ole32' | ForEach-Object { Copy-Item -LiteralPath $built (Join-Path $windowless "$_.dll") }
    # Their names tell nobody anything, so Lemma looks them up without a question.
    Copy-Item -LiteralPath 'exec\known-packages.txt' $runtime
    # What Mathlib consists of, for whoever wants some of it. This is a list and nothing of it.
    Copy-Item -LiteralPath 'exec\known-mathlib.txt' $runtime
    # The archive has only a part of the terms of what is inside Python.
    Copy-Item -LiteralPath 'exec\PYTHON-NOTICES.txt' (Join-Path $runtime 'THIRD-PARTY-NOTICES.txt')
    [IO.File]::WriteAllText((Join-Path $runtime 'runtime.txt'), (Get-List $runtime))

    $env:LEMMA_SAT_SHA256 = $null
    if ($Sat) {
        $solver = Join-Path $out 'sat'
        Copy-Item -Recurse -LiteralPath $Sat $solver
        # What counts is what has arrived.
        Assert-Sat $solver
        if ($Sign) {
            # These are no longer the files that everybody gets from the sources, so their list has to be a new one too.
            Invoke-Sign $Sign (Join-Path $solver 'cadical.exe'), (Join-Path $solver 'cake_lpr.exe')
            [IO.File]::WriteAllText((Join-Path $solver 'sat.txt'), (Get-List $solver))
        } else {
            Copy-Item -LiteralPath 'exec\sat\sat.txt' $solver
        }
        $env:LEMMA_SAT_SHA256 = Get-Sum (Join-Path $solver 'sat.txt')
    }

    Invoke-Cargo (@('build') + $where + @('-p', 'lemma-exec', '--features', 'mxc', '--bin', 'lemma-exec'))
    $beside = (New-Item -ItemType Directory (Join-Path $out 'exec')).FullName
    $helper = Join-Path $beside 'lemma-exec.exe'
    Copy-Item -LiteralPath (Join-Path $from 'lemma-exec.exe') $helper
    if ($Sign) { Invoke-Sign $Sign $helper }

    $env:LEMMA_EXEC_SHA256 = Get-Sum $helper
    $env:LEMMA_RUNTIME_SHA256 = Get-Sum (Join-Path $runtime 'runtime.txt')
    $env:LEMMA_SOURCE_REVISION = Get-Revision $source
    $words = @('build') + $where + @('-p', 'lemma', '--bin', 'lemma')
    if ($KeyOnly) { $words += '--no-default-features' }
    Invoke-Cargo $words
    foreach ($program in 'lemma.exe', 'lemma-exec.exe') {
        $inside = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Join-Path $from $program)))
        foreach ($sum in $env:LEMMA_EXEC_SHA256, $env:LEMMA_RUNTIME_SHA256, $env:LEMMA_SAT_SHA256) {
            if ($program -eq 'lemma.exe' -and $sum -and -not $inside.Contains($sum)) {
                throw 'lemma.exe does not know its other parts.'
            }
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
    if ($Sign) { Invoke-Sign $Sign (Join-Path $out 'lemma.exe') }
    'LICENSE', 'README.md', 'THIRD-PARTY-NOTICES.txt' | ForEach-Object { Copy-Item -LiteralPath $_ $out }
    Copy-Item -LiteralPath 'exec\THIRD-PARTY-NOTICES.txt' $beside
    [ordered]@{ helper = $env:LEMMA_EXEC_SHA256; runtime = $env:LEMMA_RUNTIME_SHA256; sat = $env:LEMMA_SAT_SHA256 } |
        ConvertTo-Json -Compress
} finally {
    for ($i = 0; $i -lt $names.Count; $i++) { [Environment]::SetEnvironmentVariable($names[$i], $before[$i]) }
    Pop-Location
}
