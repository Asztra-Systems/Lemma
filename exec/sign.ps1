# For package.ps1 and packaging\windows\build.ps1, if somebody gives them -Sign: a script that gets the path of one program, signs that
# file with a time stamp and ends with 0. packaging\windows\README.md has one for Azure Artifact Signing.
#
# Only what is built here from source is ever signed: lemma.exe, lemma-exec.exe, the library without windows, the two solvers, the
# uninstaller and the installer. What others have built stays as they have made it, with their signature if it has one.

# Nothing goes on with a signature that Windows does not accept, or with one that ends together with its certificate.
function Assert-Signed([string] $path) {
    $signature = Get-AuthenticodeSignature -LiteralPath $path
    if ($signature.Status -ne 'Valid') { throw "$path has no valid signature: $($signature.Status)." }
    if (-not $signature.TimeStamperCertificate) { throw "The signature of $path has no time stamp." }
}
function Invoke-Sign([string] $script, [string[]] $paths) {
    foreach ($path in $paths) {
        if ((Get-AuthenticodeSignature -LiteralPath $path).Status -ne 'NotSigned') { throw "$path is signed already." }
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script $path | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "$path could not be signed." }
        Assert-Signed $path
    }
}
