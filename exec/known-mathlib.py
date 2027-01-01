"""Makes known-mathlib.txt: python known-mathlib.py SOURCES PARTS UNPACKED

SOURCES   the archives of Mathlib and its packages at the commits of its lake-manifest.json, as GitHub gives them out:
          mathlib.tar.gz from codeload.github.com/leanprover-community/mathlib4/tar.gz/COMMIT, and so on with the name of each package
PARTS     what https://cache.mathlib.org/mathlib4-master/f/ has under the names in the list
UNPACKED  what src/compute/lean/library.py makes of them

Each line is a module: its name, its file in the cache without .ltar, the size and the SHA-256 of this file, how much room is
needed for what Lemma keeps of it, and the numbers of the lines with the modules that it imports. Those always come before it.
Without PARTS and UNPACKED it prints the first two and the last of these, which is what has to be downloaded.

The cache says nothing about what is in a file: the name comes from the source alone, as in Cache/Hashing.lean of Mathlib. So the
hashes here are those of what the cache had when this list was made.
"""
import hashlib
import json
import os
import re
import struct
import sys
import tarfile

ALL = (1 << 64) - 1
FACTOR = 0xC6A4A7935BD1E995
# Changes whenever Mathlib changes how it names files.
GENERATION = 5
KINDS = (".olean.server", ".olean.private", ".ir.sig", ".olean", ".ir")


def scramble(part):
    part = part * FACTOR & ALL
    return part ^ part >> 47


def of_text(text):
    """hash_str of Lean, a MurmurHash64A."""
    text = text.replace(b"\r\n", b"\n")
    result = 11 ^ (len(text) * FACTOR & ALL)
    whole = len(text) // 8 * 8
    for part, in struct.iter_unpack("<Q", text[:whole]):
        result = (result ^ scramble(part) * FACTOR & ALL) * FACTOR & ALL
    if len(text) > whole:
        result = (result ^ int.from_bytes(text[whole:], "little")) * FACTOR & ALL
    result = (result ^ result >> 47) * FACTOR & ALL
    return result ^ result >> 47


def of_list(parts):
    result = 7
    for part in parts:
        # lean_uint64_mix_hash
        result = (result ^ scramble(part) ^ FACTOR) * FACTOR & ALL
    return result


def skip(text, at):
    """Where the next word begins after blanks and comments. Comments can be in comments."""
    depth = 0
    while at < len(text):
        two = text[at:at + 2]
        if two == "/-" or depth and two == "-/":
            depth += 1 if two == "/-" else -1
            at += 2
        elif not depth and two == "--":
            at = text.index("\n", at)
        elif depth or text[at].isspace():
            at += 1
        else:
            break
    return at


def imports(text):
    """What stands in the header of a source."""
    found, at, is_next = [], skip(text, 0), False
    while word := re.compile(r"\S+").match(text, at):
        if is_next and word[0] != "all":
            found.append(word[0].replace("\u00ab", "").replace("\u00bb", ""))
            is_next = False
        elif word[0] == "import":
            is_next = True
        elif word[0] not in ("module", "prelude", "public", "meta", "all"):
            break
        at = skip(text, word.end())
    return found


def read(sources):
    """Every source by the name of its module, and the three files that all names depend on."""
    modules, setup = {}, {}
    for name in sorted(os.listdir(sources)):
        with tarfile.open(os.path.join(sources, name)) as archive:
            for member in archive:
                path = member.name.split("/")[1:]
                if not member.isfile() or not path:
                    continue
                if path[-1].endswith(".lean"):
                    modules[".".join(path)[:-5]] = archive.extractfile(member).read()
                if name == "mathlib.tar.gz" and len(path) == 1:
                    setup[path[0]] = archive.extractfile(member).read()
    return modules, [setup[name] for name in ("lakefile.lean", "lean-toolchain", "lake-manifest.json")]


def main(sources, parts=None, unpacked=None):
    modules, setup = read(sources)
    root = of_list([GENERATION] + [of_text(text) for text in setup])
    lines, names = {}, {}
    sys.setrecursionlimit(10_000)

    def visit(module):
        if module in names:
            return
        text = modules[module]
        needed = [other for other in imports(text.decode()) if other in modules]
        for other in needed:
            visit(other)
        path = module.split(".")
        path[-1] += ".lean"
        own = [root, of_list([of_text(part.encode()) for part in path]), of_text(text)]
        names[module] = of_list(own + [names[other] for other in needed])
        lines[module] = (len(lines) + 1, needed)

    visit("Mathlib")
    sys.stdout.reconfigure(newline="\n")
    for module, (_, needed) in lines.items():
        line = [module, f"{names[module]:016x}"]
        if parts:
            with open(os.path.join(parts, line[1] + ".ltar"), "rb") as file:
                data = file.read()
            place = [os.path.join(above, *module.split(".")) for above in roots(unpacked)]
            kept = [path + kind for path in place for kind in KINDS if os.path.isfile(path + kind)]
            line += [len(data), hashlib.sha256(data).hexdigest(), sum(map(os.path.getsize, kept))]
        print(*line, *(lines[other][0] for other in dict.fromkeys(needed)))


def roots(unpacked):
    return [os.path.join(unpacked, name, "lean") for name in sorted(os.listdir(unpacked))]


main(*sys.argv[1:])
