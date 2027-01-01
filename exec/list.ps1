# What is in a folder: the SHA-256, the size and the name of each file, in the same order wherever this runs. Lemma
# reads this as well, see read_list in src\compute\sandbox.rs.
function Get-Sum([string] $path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }
function Get-List([string] $folder) {
    $files = [string[]] @(Get-ChildItem -Recurse -Force -File -LiteralPath $folder | ForEach-Object { $_.FullName })
    [Array]::Sort($files, [StringComparer]::Ordinal)
    $lines = $files | ForEach-Object {
        $name = $_.Substring($folder.Length + 1).Replace('\', '/')
        '{0} {1} {2}' -f (Get-Sum $_), (Get-Item -Force -LiteralPath $_).Length, $name
    }
    ($lines -join "`n") + "`n"
}
