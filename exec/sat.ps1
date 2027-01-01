# Builds the two programs that Lemma uses for logical formulas, in a new folder: CaDiCaL, which looks for an answer, and
# cake_lpr, which checks the proof that there is none.
#
#   exec\sat.ps1 -Compiler <archive> -Solver <archive> -Checker <archive> -Out <new folder> [-Jobs <how many at once>]
#
# The same sources give the same two files, byte for byte, wherever this runs. So anybody can find out that they were
# made from public sources and nothing else. exec\sat\sat.txt has the hashes of what has to come out, and package.ps1
# takes nothing else.
param(
    [Parameter(Mandatory)] [string] $Compiler,
    [Parameter(Mandatory)] [string] $Solver,
    [Parameter(Mandatory)] [string] $Checker,
    [Parameter(Mandatory)] [string] $Out,
    [ValidateRange(1, 64)] [int] $Jobs = [Environment]::ProcessorCount
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'list.ps1')

$cadical = 'cadical-rel-3.0.1'
$cake = 'cake_lpr-2f20b1486c7c22d9e78417c6e956004b3f0bf1f2'
$archives = @(
    @{  # https://github.com/skeeto/w64devkit/releases/download/v2.12.1/w64devkit-x64-2.12.1.7z.exe
        Path = $Compiler
        Folder = 'w64devkit'
        Sum = '4b83a2d99084cd47a63d7845cfcf6cb21423a2b941ef59f7b17d152d82e3333a'
    }
    @{  # https://github.com/arminbiere/cadical/archive/refs/tags/rel-3.0.1.tar.gz
        Path = $Solver
        Sum = '0a8ea563b5a25f5aa064634814edab45cc0e45111ea0f5d412a565f806fd7e11'
        Folder = $cadical
        List = '70a016ba1ac8b6231a596a99cead44f78a2bdc40a2b04b2d5c5ac996d8c38afc'
    }
    @{  # https://github.com/tanyongkiam/cake_lpr/archive/2f20b14.tar.gz
        Path = $Checker
        Sum = '09296e122025e8cb481a5c22513f1369579684b2326b824a514967376bf6990a'
        Folder = $cake
        List = '5a19759cc044eacf039d2099ebb8be7d671d8c34a7e54878640d85b41680960f'
    }
)

# Runs these commands of the compiler, some of them at the same time. All names in them are relative ones, so no folder
# of this computer gets into what comes out, and the compiler finds its own parts whatever letters are in the name of
# its folder.
function Invoke-Compiler([string[]] $commands) {
    $running = @()
    try {
        foreach ($command in $commands) {
            while (@($running | Where-Object { -not $_.HasExited }).Count -ge $Jobs) { Start-Sleep -Milliseconds 20 }
            $program, $words = $command -split ' ', 2
            $start = New-Object Diagnostics.ProcessStartInfo "w64devkit\bin\$program.exe", $words
            $start.UseShellExecute = $false
            # A variable of whoever runs this could bring in other headers or libraries.
            $start.EnvironmentVariables.Clear()
            # CaDiCaL can say when it was compiled. This is when its source was changed for the last time.
            $start.EnvironmentVariables['SOURCE_DATE_EPOCH'] = '1784475655'
            $running += [Diagnostics.Process]::Start($start)
        }
    } finally {
        # Also if one of them did not start. The others still use the folder that goes away after this.
        $running | ForEach-Object { $_.WaitForExit() }
    }
    if ($running | Where-Object ExitCode -ne 0) { throw 'The compiler has failed.' }
}

if (Test-Path -LiteralPath $Out) { throw 'The folder has to be a new one.' }
$archives | ForEach-Object { $_.Path = (Resolve-Path -LiteralPath $_.Path).Path }
# It is made at the end, so nothing is left of a run that has failed.
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
$work = (New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) "lemma-sat-$([Guid]::NewGuid())")).FullName
$before = [Environment]::CurrentDirectory
Push-Location -LiteralPath $work
try {
    [Environment]::CurrentDirectory = $work
    foreach ($archive in $archives) {
        # tar does not find an archive if its folder has a letter that the code page of this computer does not have.
        Copy-Item -LiteralPath $archive.Path archive
        if ((Get-Sum "$work\archive") -ne $archive.Sum) {
            if (-not $archive.List) { throw "$($archive.Path) is not the archive that belongs here." }
            # GitHub packs sources again whenever it likes, and then only the hash of the archive is another one.
            Write-Warning "$($archive.Path) is not the archive that was here before. The files in it decide."
        }
        # Only this folder of it. Whatever else is in there could take the place of the compiler or of our own files.
        # configure is a link, which not everybody may make, and nobody needs it here.
        & "$env:SystemRoot\System32\tar.exe" -xf archive --exclude "$cadical/src/configure" $archive.Folder
        if ($LASTEXITCODE -ne 0) { throw "$($archive.Path) could not be read." }
        if ($archive.List) {
            [IO.File]::WriteAllText("$work\list.txt", (Get-List "$work\$($archive.Folder)"))
            $is_known = (Get-Sum "$work\list.txt") -eq $archive.List
            if (-not $is_known) { throw "$($archive.Path) has other files than it should." }
        }
    }

    Copy-Item -Recurse -LiteralPath (Join-Path $PSScriptRoot 'sat') own
    'own\sys', 'solver', 'checker', 'sat' | ForEach-Object { $null = New-Item -ItemType Directory $_ }
    # basis_ffi.c asks for this header of Linux, and takes nothing from it that Windows would need.
    $null = New-Item own\sys\mman.h
    # Everything but a test program of theirs that needs Linux. In the same order wherever this runs.
    $names = [string[]] (Get-ChildItem "$cadical\src\*.cpp" | Where-Object Name -ne 'mobical.cpp' | ForEach-Object Name)
    [Array]::Sort($names, [StringComparer]::Ordinal)
    # Without _FILE_OFFSET_BITS a formula of 2 GiB or more would not exist for it.
    $flags = '-O3 -DNDEBUG -DNBUILD -DNUNLOCKED -D_FILE_OFFSET_BITS=64 -pipe -c'
    Invoke-Compiler (@($names | ForEach-Object { "g++ -std=c++11 $flags $cadical/src/$_ -o solver/$_.o" }) + @(
        "gcc $flags $cadical/src/kitten.c -o solver/kitten.c.o"
        "gcc -O2 -idirafter own -include own/cake_lpr.h -pipe -c $cake/basis_ffi.c -o checker/basis_ffi.o"
        "gcc -pipe -c $cake/cake_lpr.S -o checker/cake_lpr.o"
        'gcc -O2 -pipe -c own/windows.c -o windows.o'
    ))
    # gcc would give the linker the whole names of its libraries, which it does not find in every folder.
    $gcc = 'w64devkit/lib/gcc/x86_64-w64-mingw32/16.2.0'
    $link = "ld -m i386pep -Bstatic -s --no-insert-timestamp -L$gcc -Lw64devkit/lib"
    $link += " w64devkit/lib/crt2.o $gcc/crtbegin.o windows.o"
    $libraries = '-lstdc++ -lmingw32 -lgcc -lmingwex -lmsvcrt -lpthread -lkernel32'
    $libraries = "--start-group $libraries --end-group $gcc/crtend.o"
    $objects = ($names + 'kitten.c' | ForEach-Object { "solver/$_.o" }) -join ' '
    Invoke-Compiler @(
        "$link $objects $libraries -o sat/cadical.exe"
        "$link checker/basis_ffi.o checker/cake_lpr.o $libraries -o sat/cake_lpr.exe"
    )
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'SAT-NOTICES.txt') sat\THIRD-PARTY-NOTICES.txt

    $list = Get-List "$work\sat"
    if ($list -cne [IO.File]::ReadAllText("$work\own\sat.txt")) { throw "This is not what should come out:`n$list" }
    $null = New-Item -ItemType Directory $Out
    Copy-Item sat\* $Out
} finally {
    Pop-Location
    [Environment]::CurrentDirectory = $before
    Remove-Item -Recurse -Force -LiteralPath $work
}
