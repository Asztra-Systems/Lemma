# Makes what people download: the installer, the same as a ZIP, their hashes, and a draft for WinGet. All of it has the same files.
#
#   packaging\windows\build.ps1 -Nsis <folder> -Out <new folder> -Python <archive> -Sat <folder> [-Sign <script>]
#   packaging\windows\build.ps1 -Nsis <folder> -Out <new folder> -Package <folder>
#
# -Python and -Sat are what exec\package.ps1 takes. -Package is a folder that it has made before, and then nothing is compiled.
# -Nsis is the unpacked nsis-3.13.zip, see README.md here. It is needed for this and never on the computer of anybody else.
# -Sign signs, see README.md here as well. Without it nothing is signed, and nothing says that it is.
# -Terms is a text that people have to agree to before they install this, see README.md here. Without it nobody is asked anything.
# -Trial is for tests: the installer then writes everything to this key of HKEY_CURRENT_USER and leaves the real PATH alone.
param(
    [Parameter(Mandatory)] [string] $Nsis,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Package,
    [string] $Python,
    [string] $Sat,
    [string] $Sign,
    [string] $Terms,
    [string] $Trial,
    [string] $Version
)
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot)
. (Join-Path $root 'exec\list.ps1')
. (Join-Path $root 'exec\sign.ps1')
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

$makensis = (Resolve-Path -LiteralPath (Join-Path $Nsis 'makensis.exe')).Path
if ((Get-Sum $makensis) -ne '4ec390d0f96f9728507fbc2f4e91311dd90bfc6c8ddfe2159357b3651ae151c0') { throw 'This is not the makensis.exe of NSIS 3.13.' }
if (Test-Path -LiteralPath $Out) { throw 'The folder has to be a new one.' }
if ($Package -and $Sign) { throw 'What is in lemma.exe about its other parts has to be written after these are signed. Use -Python and -Sat.' }
if (-not $Package -and -not $Python) { throw 'Name a -Package, or -Python and -Sat to make one.' }
$cargo = Get-Content -Raw -LiteralPath (Join-Path $root 'Cargo.toml')
if ($cargo -notmatch '(?m)^version = "(\d+\.\d+\.\d+)"') { throw 'Cargo.toml has no version.' }
$real = $Matches[1]
# For tests of an update. lemma.exe itself says what it is, so the installer of another version stops when it tries that.
if (-not $Version) { $Version = $real } elseif (-not $Trial) { throw '-Version is for tests with -Trial.' }

if ($Terms) {
    $agreement = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Terms).Path).Trim()
    if (-not $agreement) { throw 'There is nothing in the file with the terms.' }
}

$out = (New-Item -ItemType Directory $Out).FullName
if (-not $Package) {
    $Package = Join-Path $out 'package'
    $words = @{ Python = $Python; Out = $Package }
    if ($Sat) { $words.Sat = $Sat }
    if ($Sign) { $words.Sign = $Sign }
    & (Join-Path $root 'exec\package.ps1') @words | Out-Host
}
$from = (Resolve-Path -LiteralPath $Package).Path.TrimEnd('\')

# What belongs together is together: the lists of its parts are right, and lemma.exe knows exactly these.
$program = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$from\lemma.exe"))
foreach ($part in @{ Name = 'python'; List = 'runtime.txt' }, @{ Name = 'sat'; List = 'sat.txt' }) {
    $list = Join-Path $from "$($part.Name)\$($part.List)"
    $told = [IO.File]::ReadAllText($list)
    $there = (Get-List "$from\$($part.Name)") -split "`n" | Where-Object { $_ -and $_ -notmatch " $([regex]::Escape($part.List))$" }
    if (($there -join "`n") + "`n" -cne $told) { throw "The folder $($part.Name) is not what its list says." }
    if (-not $program.Contains((Get-Sum $list))) { throw "lemma.exe does not know this folder $($part.Name)." }
}
if (-not $program.Contains((Get-Sum "$from\exec\lemma-exec.exe"))) { throw 'lemma.exe does not know this lemma-exec.exe.' }

$name = "Lemma-$Version-windows-x64"
$tree = Join-Path $out $name
$bin = New-Item -ItemType Directory "$tree\bin"
$licenses = New-Item -ItemType Directory "$tree\licenses"
Copy-Item -LiteralPath "$from\lemma.exe" $bin
'exec', 'python', 'sat' | ForEach-Object { Copy-Item -Recurse -LiteralPath "$from\$_" $bin }
Copy-Item -LiteralPath "$root\README.md" $tree
# These stay where they are as well, because the lists above name them. Here people find them.
$texts = [ordered]@{
    'LICENSE' = 'Lemma-LICENSE.txt'; 'THIRD-PARTY-NOTICES.txt' = 'Lemma-THIRD-PARTY-NOTICES.txt'
    'exec\THIRD-PARTY-NOTICES.txt' = 'Sandbox-THIRD-PARTY-NOTICES.txt'; 'python\LICENSE.txt' = 'Python-LICENSE.txt'
    'python\THIRD-PARTY-NOTICES.txt' = 'Python-THIRD-PARTY-NOTICES.txt'; 'sat\THIRD-PARTY-NOTICES.txt' = 'Solver-THIRD-PARTY-NOTICES.txt'
}
foreach ($one in $texts.GetEnumerator()) { Copy-Item -LiteralPath "$from\$($one.Key)" "$licenses\$($one.Value)" }
Copy-Item -LiteralPath "$Nsis\COPYING" "$licenses\Installer-LICENSE.txt"
# Without the mark at the beginning NSIS would read it in some other encoding.
if ($Terms) { [IO.File]::WriteAllText("$licenses\Component-TERMS.txt", ($agreement -replace '\r?\n', "`r`n") + "`r`n", [Text.UTF8Encoding]::new($true)) }

# The same files give the same ZIP, whenever and wherever it is made.
$files = [string[]] @(Get-ChildItem -Recurse -Force -File -LiteralPath $tree | ForEach-Object { $_.FullName })
[Array]::Sort($files, [StringComparer]::Ordinal)
$zip = [IO.Compression.ZipFile]::Open("$out\$name.zip", 'Create')
try {
    foreach ($file in $files) {
        $entry = $zip.CreateEntry($file.Substring($out.Length + 1).Replace('\', '/'), 'Optimal')
        $entry.LastWriteTime = [DateTimeOffset]::new(2026, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
        $to = $entry.Open()
        $bytes = [IO.File]::ReadAllBytes($file)
        $to.Write($bytes, 0, $bytes.Length)
        $to.Dispose()
    }
} finally { $zip.Dispose() }

# What the installer puts there, so that it and its uninstaller delete exactly that. Folders come after what is in them.
$lists = (New-Item -ItemType Directory "$out\lists").FullName
foreach ($part in 'bin', 'licenses') {
    $all = [Collections.Generic.List[string]]::new()
    Get-ChildItem -Recurse -Force -LiteralPath "$tree\$part" | ForEach-Object {
        $all.Add("$(if ($_.PSIsContainer) { 'D' } else { 'F' }) " + $_.FullName.Substring("$tree\$part\".Length))
    }
    $ordered = [string[]] ($all | Where-Object { $_[0] -eq 'F' }) + [string[]] ($all | Where-Object { $_[0] -eq 'D' } | Sort-Object { $_.Length } -Descending)
    [IO.File]::WriteAllText("$lists\$part.txt", (($ordered | Where-Object { $_ }) -join "`r`n") + "`r`n", [Text.Encoding]::Unicode)
}
$kilobytes = [int] (($files | ForEach-Object { (Get-Item -Force -LiteralPath $_).Length } | Measure-Object -Sum).Sum / 1KB)
$setup = "$out\$name-setup$(if ($Trial) { '-trial' }).exe"
$words = '/V2', '/INPUTCHARSET', 'UTF8', "/DVERSION=$Version", "/DPAYLOAD=$tree", "/DLISTS=$lists", "/DKILOBYTES=$kilobytes", "/DPROGRAM=$real", "/DOUTPUT=$setup"
if ($Trial) { $words += "/DTRIAL=$Trial" }
if ($Terms) { $words += "/DTERMS=$licenses\Component-TERMS.txt", "/DTERMS_SUM=$(Get-Sum "$licenses\Component-TERMS.txt")" }
if ($Sign) {
    # NSIS calls this for the uninstaller before that goes into the installer, and then for the installer.
    $words += "/DSIGN=powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$((Resolve-Path -LiteralPath $Sign).Path)`""
}
& $makensis @words "$PSScriptRoot\lemma.nsi" | Out-Host
if ($LASTEXITCODE -ne 0) { throw 'The installer could not be made.' }
if ($Sign) { Assert-Signed $setup }
Remove-Item -Recurse -Force -LiteralPath $lists

$made = "$name-setup$(if ($Trial) { '-trial' }).exe", "$name.zip"
[IO.File]::WriteAllText("$out\SHA256SUMS.txt", (($made | ForEach-Object { "$(Get-Sum "$out\$_") *$_`n" }) -join ''))
if (-not $Trial) {
    $winget = (New-Item -ItemType Directory "$out\winget").FullName
    Get-ChildItem -LiteralPath "$PSScriptRoot\winget" -Filter *.yaml | ForEach-Object {
        $text = [IO.File]::ReadAllText($_.FullName).Replace('{VERSION}', $Version).Replace('{SHA256}', (Get-Sum $setup).ToUpperInvariant())
        # WinGet shows an agreement before it starts the installer, and only then may it say that somebody has agreed.
        if ($Terms -and $_.Name -match 'locale') {
            $lines = ($agreement -split '\r?\n' | ForEach-Object { "    $_".TrimEnd() }) -join "`n"
            $text = $text.TrimEnd() + "`nAgreements:`n- AgreementLabel: Terms for components of others`n  Agreement: |-`n$lines`n"
        }
        if ($Terms -and $_.Name -match 'installer') { $text = $text.TrimEnd() + "`nInstallerSwitches:`n  Custom: /ACCEPTTERMS`n" }
        [IO.File]::WriteAllText("$winget\$($_.Name)", $text)
    }
}
$made | ForEach-Object { '{0,12:N0} bytes  {1}' -f (Get-Item -LiteralPath "$out\$_").Length, $_ }
