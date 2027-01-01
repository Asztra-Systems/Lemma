"""Takes out of the archive of Lean what Lemma needs: python toolchain.py ARCHIVE FOLDER

This runs in the sandbox. Lemma has compared the archive with its SHA-256, and afterwards it compares what is here with a list.
"""
import hashlib
import os
import struct
import sys
import tarfile

PROGRAMS = {"lean.exe", "leantar.exe", "con-ron.exe", "nanoda_bin.exe", "cadical.exe", "libInit_shared.dll",
            "libleanshared.dll", "libleanshared_1.dll", "libleanshared_2.dll", "libleanshared_3.dll", "libLake_shared.dll"}
# These belong to programs that are not here.
UNUSED = {"LeanIR", "Leanc", "LakeMain", "LeanChecker"}
KINDS = (".olean", ".olean.server", ".olean.private", ".ir", ".ir.sig")
PATCHED = "libInit_shared.dll"
BEFORE = "cdcad0125d8ec92f5f1d82a45184dec004059aadab8f286abb7a1ec117c15d1c"
AFTER = "baf3c452d74d0e4e0f29fc199c1f86c262e670fb30a1f8deebc3f80ef8ce9c9e"


def is_needed(path):
    if path[0] == "bin":
        return len(path) == 2 and path[1] in PROGRAMS
    if path[:2] == ["lib", "lean"]:
        return len(path) > 2 and path[-1].endswith(KINDS) and path[2].split(".")[0] not in UNUSED \
            and path[2:] != ["LeanExport.olean"]
    return len(path) == 1 and path[0] in ("LICENSE", "LICENSES")


def without_desktop(data):
    """This library names three others that show windows, for the console and for certificates. They do not load in the sandbox,
    and then no part of Lean does. So their functions come from elsewhere: two from the libraries that they really are in, and
    those of USER32, which nobody calls here, are all one that takes nothing and returns 0. Nothing gets another size."""
    data = bytearray(data)

    def number(at, kind="<I"):
        return struct.unpack_from(kind, data, at)[0]

    header = number(60)
    optional = header + 24
    first = optional + number(header + 20, "<H")
    sections = [struct.unpack_from("<IIII", data, first + 40 * i + 8) for i in range(number(header + 6, "<H"))]

    def place(address):
        return next(address - start + file for _, start, size, file in sections if start <= address < start + size)

    def text(address):
        return bytes(data[place(address):data.index(0, place(address))])

    def functions(library):
        """Where each one is named, and where the name is."""
        at, found = place(number(library)), []
        while number(at, "<Q"):
            found.append((at, number(at, "<Q")))
            at += 8
        return found

    libraries, at = {}, place(number(optional + 120))
    while number(at + 12):
        libraries[text(number(at + 12)).lower().removesuffix(b".dll")] = at
        at += 20
    windows, shell, com = (libraries[name] for name in (b"user32", b"shell32", b"ole32"))
    assert [text(name + 2) for _, name in functions(shell)] == [b"SHGetKnownFolderPath"]
    assert [text(name + 2) for _, name in functions(com)] == [b"CoTaskMemFree"]
    # The names of the functions of USER32 lie one behind the other, and nobody needs them any more.
    names = sorted((name, name + 3 + len(text(name + 2))) for _, name in functions(windows))
    start, end = names[0][0], names[-1][1]
    assert all(later - end in (0, 1) for (_, end), (later, _) in zip(names, names[1:]))
    texts = [b"\0\0IsDebuggerPresent\0\0", b"api-ms-win-core-com-l1-1-0.dll\0", b"api-ms-win-shell-shellfolders-l1-1-0.dll\0"]
    places = [start + sum(map(len, texts[:i])) for i in range(3)]
    data[place(start):place(end)] = b"".join(texts).ljust(end - start, b"\0")
    for at, _ in functions(windows):
        struct.pack_into("<Q", data, at, places[0])
    struct.pack_into("<I", data, windows + 12, number(libraries[b"kernel32"] + 12))
    struct.pack_into("<I", data, com + 12, places[1])
    struct.pack_into("<I", data, shell + 12, places[2])
    return bytes(data)


def main(archive, folder):
    made = set()
    with tarfile.open(archive, "r|zst") as members:
        for member in members:
            path = member.name.split("/")[1:]
            if not member.isfile() or not path or ".." in path or not is_needed(path):
                continue
            to = os.path.join(folder, *path)
            above = os.path.dirname(to)
            if above not in made:
                os.makedirs(above, exist_ok=True)
                made.add(above)
            with members.extractfile(member) as source, open(to, "xb") as target:
                while piece := source.read(1 << 20):
                    target.write(piece)
    patched = os.path.join(folder, "bin", PATCHED)
    with open(patched, "r+b") as library:
        data = library.read()
        assert hashlib.sha256(data).hexdigest() == BEFORE
        data = without_desktop(data)
        assert hashlib.sha256(data).hexdigest() == AFTER
        library.seek(0)
        library.write(data)


main(*sys.argv[1:])
