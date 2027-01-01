# What is in a folder: the SHA-256, the size and the name of each file, in the same order wherever this runs. Lemma
# reads this as well, see read_list in src\compute\sandbox.rs.
function Get-Sum([string] $path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }
# The commit that this is built from, with a + if there is anything that is not in it. Nothing if nobody can say that.
function Get-Revision([string] $folder) {
    # What it says on standard error would end this script.
    $ErrorActionPreference = 'Continue'
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { return $null }
    $commit = & git -C $folder rev-parse HEAD 2>$null
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $folder '.git'))) { return $null }
    $changes = & git -C $folder status --porcelain 2>$null
    if ($changes) { "$commit+" } else { "$commit" }
}
function Get-List([string] $folder) {
    $files = [string[]] @(Get-ChildItem -Recurse -Force -File -LiteralPath $folder | ForEach-Object { $_.FullName })
    [Array]::Sort($files, [StringComparer]::Ordinal)
    $lines = $files | ForEach-Object {
        $name = $_.Substring($folder.Length + 1).Replace('\', '/')
        '{0} {1} {2}' -f (Get-Sum $_), (Get-Item -Force -LiteralPath $_).Length, $name
    }
    ($lines -join "`n") + "`n"
}
