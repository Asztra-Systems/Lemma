# The installer for Windows

`build.ps1` makes everything that people download, from one folder, so that the installer and the ZIP have the same files:

| | |
| --- | --- |
| `Lemma-<version>-windows-x64-setup.exe` | The installer. `lemma.nsi` and `path.nsh` say what it does |
| `Lemma-<version>-windows-x64.zip` | The same without an installer. The same files always give the same ZIP |
| `Lemma-<version>-windows-x64` | The same, unpacked |
| `SHA256SUMS.txt` | The hashes of the first two |
| `winget` | A draft for WinGet. Nobody has handed it in, and its address leads nowhere yet |

Get [nsis-3.13.zip](https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/) and unpack it somewhere. Nothing is installed, and only this
script needs it. The other two are the [Python archive and the solver](../../README.md#with-python).

```powershell
packaging\windows\build.ps1 -Nsis C:\PATH\nsis-3.13 -Out C:\A\NEW\FOLDER -Python ARCHIVE -Sat FOLDER
```

With `-Package FOLDER` instead of the last two it takes what `exec\package.ps1` has made before, and compiles nothing.

`host.ps1` makes the folder that another program brings along instead, for all of Lemma or with `-KeyOnly` without ChatGPT plans. It
asks that Lemma once what it can do and writes `manifest.json`. [The protocol](../../docs/protocol.md) says the rest.

## What the installer promises

- It arrives beside what is there, and its `lemma.exe` has to start once. Then `bin` is replaced as a whole by renaming it. If
  something fails before that, nothing has changed. If the computer stops in between, the next start of the installer puts it right.
- It never ends a Lemma that is running. It waits two seconds, says so, and ends with 3 if nobody is there to answer.
- It deletes what its own list `bin\files.txt` names and nothing else. A file that it does not know stays, if need be in a folder
  `kept-…` beside `bin`.
- It adds one entry to the PATH of the user, at the end, and takes out that one again. Everything else there stays as it is, also
  references such as `%USERPROFILE%` and a PATH of any length. An entry that somebody else has made stays.
- It never touches `%LOCALAPPDATA%\Lemma` or `LEMMA_HOME`.

To try a change, add `-Trial Software\SomeKey`. Then the installer writes its PATH and its registration to that key of
`HKEY_CURRENT_USER`, and with `/S /D=C:\A\FOLDER` it touches nothing that is real. `-Version 9.9.9` makes one that counts as newer.

## Terms for components of others

Lemma is under Apache-2.0, and nobody has to agree to anything for it. Some of its components are not, above all the C runtime of
Microsoft. Their notices are in `licenses` and beside each part. Whether people have to agree to more than that is a question for a lawyer.
If the answer is yes, `build.ps1 -Terms FILE` puts a text in every channel. The text has to come from whoever publishes Lemma.
There is none here, and without `-Terms` nothing below happens:

| | |
| --- | --- |
| The installer | One more page with the text and a box to tick. An update asks again only if the text has changed |
| `/S` | Ends with 4 and changes nothing, unless `/ACCEPTTERMS` is there or the same text was agreed to before |
| The ZIP | The text as `licenses\Component-TERMS.txt`. It asks nothing, and neither does Lemma. If that is not enough, the page with the download has to ask |
| WinGet | The text in the manifest as an agreement, which WinGet shows before it installs, and `/ACCEPTTERMS` for the installer |
| Another program that brings Lemma | Has to ask in its own installer, and then passes `/ACCEPTTERMS` on |

A build from the sources never needs this.

## Where the runtime of Microsoft comes from

- `vcruntime140.dll` and `vcruntime140_1.dll` come with the Python archive, and `exec\package.ps1` knows the SHA-256 of that.
  `runtime.txt` has the hash of each file, `lemma.exe` has the hash of `runtime.txt`, and `build.ps1` compares everything again. A file
  that was changed, swapped or added stops the build, and later stops Lemma. Nothing strips these two or signs them.
- `lemma.exe` and `lemma-exec.exe` have the release versions of `libcmt`, `libvcruntime` and `libucrt` in them. The first two come from
  Visual Studio, the third from the Windows SDK. To see it, link once with `-Clink-arg=/MAP:FILE`.
- Note for every release which edition of Visual Studio, which MSVC and which Windows SDK were used. No preview, and nothing from `debug_nonredist`.

## Signing

Nothing is signed, and no build needs a certificate. `-Sign SCRIPT` is there for later. The script gets the path of one file, signs
it with a time stamp and ends with 0. Windows has to accept each signature and find a time stamp, or the build stops.

A signature changes a file, and parts of Lemma contain the SHA-256 of others. So the order is fixed:

1. Everything is built without a signature, and the two solvers are compared with the hashes in `exec\sat\sat.txt`, which anybody gets
   from the sources. Do this once without `-Sign` as well, on two computers, and compare. That is the check that a build is
   reproducible. Signed files have a time in them and never are.
2. Signed: the library without windows, the two solvers, `lemma-exec.exe`.
3. The lists `runtime.txt` and `sat.txt` are written from the files as they are now.
4. `lemma.exe` is built with the hashes of these three, and signed.
5. The uninstaller is signed, goes into the installer, and that is signed.
6. `SHA256SUMS.txt` and the draft for WinGet come last.

Lemma checks its parts in the same way with and without signatures. Files of others, such as `python.exe`, the DLLs of Python and the
runtime of Visual C++, are never signed here and keep the signature that they have, if any. The same goes for compilers and packages that Lemma gets later, and for
every program of a model.

With Azure Artifact Signing, which needs an account whose identity Microsoft has checked, the script would be this. It has never
been run:

```powershell
param([string] $file)
# winget install -e --id Microsoft.Azure.ArtifactSigningClientTools, then `az login` with the role Artifact Signing Certificate Profile Signer.
# metadata.json has Endpoint, CodeSigningAccountName and CertificateProfileName. It is no secret, and keys belong neither there nor here.
signtool.exe sign /v /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256 /dlib C:\PATH\Azure.CodeSigning.Dlib.dll /dmdf C:\PATH\metadata.json $file
exit $LASTEXITCODE
```

Its certificates are valid for three days, so a signature without a time stamp would be worthless after that.

## A new version

Change `version` in `Cargo.toml`, build, and try the new installer over the last one with `-Trial`. An older Lemma can refuse
conversations that a newer one has opened. So the installer asks before it goes back, and without a window it refuses.

## Before something is published

1. Who publishes it, and with which license of Visual Studio, is written down. So are the versions of MSVC, the Windows SDK and Rust.
2. Somebody who can judge it has answered whether the notices are enough. If not, `-Terms` has the text that they approved.
3. Two builds without a signature are the same, on two computers.
4. `licenses` has a notice for everything in the package, and the sources that those notices promise can be had.
5. Everything is signed in the order above, the two DLLs of Microsoft still have only the signature of Microsoft, and
   Lemma passes its tests with the sandbox again, now with signed files.
6. The installer works on a clean Windows 10 and 11, and somebody has seen what Smart App Control and SmartScreen say.
7. Only then: `SHA256SUMS.txt` from the final files, the release, and after that WinGet with its address and hash.
