"""Unpacks packages of MSYS2 and writes down what a compiler has to know about them. This runs in the sandbox.

library.py list <database> <new file>         every package that there is, as JSON
library.py unpack <folder> <archive>          one library, and facts.json about it
library.py compiler <folder> <archive>...     what it takes to compile C and C++ and to link it with libraries
"""

import compression.zstd
import json
import os
import re
import shlex
import shutil
import sys
import tarfile

ROOT = "ucrt64/"
PREFIX = "mingw-w64-ucrt-x86_64-"
# A header, a library, what a library says about itself, what a program loads, and under which terms all that comes.
LIBRARY = re.compile(r"include/.+|lib/[^/]+\.a|lib/[^/]+/include/.+|(lib|share)/pkgconfig/[^/]+\.pc|bin/[^/]+\.dll|share/licenses/.+")
GCC = r"lib/gcc/x86_64-w64-mingw32/[\d.]+/"
# The libraries of Windows that a program can need which has no window.
WINDOWS = (
    "msvcrt ucrt ucrtbase mingwex mingw32 mingwthrd moldname m kernel32 advapi32 psapi user32 gdi32 shell32 ole32 oleaut32 uuid "
    "ws2_32 mswsock iphlpapi bcrypt ncrypt crypt32 secur32 winmm shlwapi dbghelp ntdll userenv rpcrt4 version synchronization "
    "setupapi cfgmgr32 powrprof"
).split()
COMPILER = {
    "gcc": re.compile(
        rf"bin/(gcc|g\+\+)\.exe|{GCC}(cc1|cc1plus)\.exe|{GCC}(crtbegin|crtend|crtfastmath)\.o|{GCC}lib(gcc|gcc_eh)\.a|"
        rf"{GCC}(include|include-fixed)/.+|include/c\+\+/.+|lib/lib(gcc_s|stdc\+\+|stdc\+\+\.dll|stdc\+\+exp|supc\+\+)\.a|share/licenses/.+"
    ),
    "binutils": re.compile(r"bin/(ar|ld)\.exe|x86_64-w64-mingw32/bin/as\.exe|share/licenses/.+"),
    "crt": re.compile(rf"lib/(crt2|dllcrt2)\.o|lib/lib({'|'.join(WINDOWS)})\.a|include/.+|share/licenses/.+"),
    "headers": re.compile(r"include/(?!ddk/|wrl/|GL/|KHR/|gdiplus/).+|share/licenses/.+"),
    "winpthreads": re.compile(r"include/.+|lib/[^/]+\.a|share/licenses/.+"),
    "libgomp": re.compile(rf"lib/libgomp\.a|bin/[^/]+\.dll|{GCC}include/.+|share/licenses/.+"),
    "libquadmath": re.compile(r"lib/libquadmath\.a|bin/[^/]+\.dll|share/licenses/.+"),
    "libatomic": re.compile(r"lib/libatomic\.a|bin/[^/]+\.dll|share/licenses/.+"),
}
# Everything else is only there because the compiler itself loads it.
LOADED = re.compile(r"bin/[^/]+\.dll|share/licenses/.+")


def database(path):
    with compression.zstd.open(path) as raw, tarfile.open(fileobj=raw, mode="r|") as tar:
        for item in tar:
            if not item.name.endswith("/desc"):
                continue
            entry = {}
            for block in tar.extractfile(item).read().decode().split("\n\n"):
                name, *lines = block.strip().split("\n")
                entry[name.strip("%")] = lines
            yield entry


def short(name):
    """Whatever is not for this kind of program has another prefix, and nobody needs it to compile anything."""
    return name.removeprefix(PREFIX) if name.startswith(PREFIX) else None


def listed(path, into):
    packages = []
    for entry in database(path):
        one = lambda key: (entry.get(key) or [""])[0]
        many = lambda key: [name for name in map(short, entry.get(key, [])) if name]
        packages.append({
            "name": short(one("NAME")), "base": one("BASE"), "version": one("VERSION"), "file": one("FILENAME"),
            "sha256": one("SHA256SUM"), "bytes": int(one("CSIZE")), "unpacked": int(one("ISIZE")),
            "terms": ", ".join(text.removeprefix("spdx:").removeprefix("spdx-") for text in entry.get("LICENSE", [])),
            "about": one("DESC"), "needs": many("DEPENDS"), "offers": many("PROVIDES"), "clashes": many("CONFLICTS"),
        })
    packages.sort(key=lambda package: package["name"])
    with open(into, "x", encoding="utf-8") as file:
        json.dump(packages, file, ensure_ascii=False)


ODD = re.compile(r'[<>:"|?*\\\x00-\x1f]|(^|/)(\.\.?|(con|prn|aux|nul|com\d|lpt\d)(\.[^/]*)?)(/|$)|[. ](/|$)', re.I)


def unpack(archive, folder, is_kept):
    """Whatever has a name that means something else to Windows is left out."""
    done = set()
    with compression.zstd.open(archive) as raw, tarfile.open(fileobj=raw, mode="r|") as tar:
        for item in tar:
            name = item.name.removeprefix(ROOT)
            if name == item.name or ODD.search(name) or not is_kept(name) or not (item.isfile() or item.islnk()):
                continue
            to = os.path.join(folder, name)
            os.makedirs(os.path.dirname(to), exist_ok=True)
            if item.islnk():
                first = item.linkname.removeprefix(ROOT)
                # The first one can have a name that nobody wanted. It is in there before, and nobody can go back.
                if first not in done:
                    raise SystemExit(f"{name} is another name of {first}, which is not here")
                shutil.copyfile(os.path.join(folder, first), to)
            else:
                with open(to, "xb") as file:
                    shutil.copyfileobj(tar.extractfile(item), file, 1 << 20)
            done.add(name)
    return done


def symbols(path):
    """What an archive has to offer. Its first member says that for the linker."""
    with open(path, "rb") as file:
        if file.read(8) != b"!<arch>\n":
            return set()
        head = file.read(60)
        if head[:16].rstrip() != b"/":
            return set()
        table = file.read(int(head[48:58]))
    count = int.from_bytes(table[:4])
    return set(table[4 + 4 * count:].split(b"\0")[:count])


def config(path):
    """Reads what pkg-config would read. Everything in there is below one folder, wherever that was."""
    names, fields = {}, {}
    with open(path, encoding="utf-8", errors="replace") as file:
        for line in file:
            found = re.match(r"\s*([\w.]+)\s*([:=])\s*(.*?)\s*$", line.split("#")[0])
            if found:
                (names if found[2] == "=" else fields)[found[1]] = found[3]
    names["prefix"] = names["pc_sysrootdir"] = ""

    def words(field):
        text = fields.get(field, "")
        for _ in range(9):
            text = re.sub(r"\$\{([\w.]+)\}", lambda found: names.get(found[1], ""), text)
        try:
            return [word.replace("/ucrt64/", "/") for word in shlex.split(text)]
        except ValueError:
            return []

    return words


def facts(folder, name):
    there = {}
    for file in sorted(os.listdir(os.path.join(folder, "lib")) if os.path.isdir(os.path.join(folder, "lib")) else []):
        if file.endswith(".a"):
            stem = file.removesuffix(".a").removesuffix(".dll").removeprefix("lib")
            # The one that loads a DLL counts, if there is one, as it does for everybody who uses these packages. That of PARI is empty.
            if stem not in there or (file.endswith(".dll.a") and symbols(os.path.join(folder, "lib", file))):
                there[stem] = f"lib/{file}"
    # Several libraries can have the same functions for different sizes of numbers, or for one way or another to use threads. Nobody
    # can use two of these at once. The one with the shortest name is what the package is called after.
    known, chosen, left = set(), {}, []
    for stem in sorted(there, key=lambda stem: (stem != name.removeprefix("lib"), len(stem), stem)):
        own = {symbol for symbol in symbols(os.path.join(folder, there[stem])) if not re.match(rb"_Z(T|N?K?S|NK?9__gnu|G)|_head_|__nm_", symbol)}
        if own and len(own & known) * 2 > len(own):
            left.append(there[stem])
            continue
        known |= own
        chosen[stem] = there[stem]
    include, defines, system = ["include"], [], []
    for place in ("lib/pkgconfig", "share/pkgconfig"):
        at = os.path.join(folder, place)
        for file in sorted(os.listdir(at)) if os.path.isdir(at) else []:
            words = config(os.path.join(at, file))
            asked = [word[2:] for word in words("Libs") if word.startswith("-l")]
            own = [stem for stem in asked if stem in there]
            if any(stem not in chosen for stem in own):
                continue
            is_static = any(not chosen[stem].endswith(".dll.a") for stem in own)
            flags = words("Cflags") + (words("Cflags.private") if is_static else [])
            for flag in flags:
                if flag.startswith("-I") and os.path.isdir(os.path.join(folder, flag[2:].strip("/") or ".")):
                    include.append(flag[2:].strip("/") or "include")
                elif re.fullmatch(r"-D[A-Za-z_]\w*(=[\w.+-]*)?", flag):
                    defines.append(flag[2:])
            asked += [word[2:] for word in words("Libs.private") if word.startswith("-l")]
            system += [stem for stem in asked if stem not in there and re.fullmatch(r"[\w.+-]+", stem)]
    only = lambda items: list(dict.fromkeys(items))
    is_there = os.path.isdir(os.path.join(folder, "include"))
    return {"include": [at for at in only(include) if is_there or at != "include"], "defines": only(defines),
            "archives": list(chosen.values()), "left": left, "system": only(system)}


def compiler(folder, archives):
    for archive in archives:
        name = re.sub(r"-[^-]+-[^-]+-any\.pkg\.tar\.zst$", "", os.path.basename(archive)).removeprefix(PREFIX)
        kept = COMPILER.get(name, LOADED)
        # `as` and `ld` are other names of files that are not needed themselves.
        extra = ("bin/c++.exe", "bin/cc.exe", "bin/as.exe", "bin/ld.bfd.exe")
        done = unpack(archive, folder, lambda name: kept.fullmatch(name) or name in extra)
        for name in extra:
            if name in done:
                os.remove(os.path.join(folder, name))
    # Each of them finds what it loads beside itself, and none of them depends on where somebody looks for programs.
    own = [name for name in os.listdir(os.path.join(folder, "bin")) if name.endswith(".dll")]
    gcc = os.path.join(folder, "lib/gcc/x86_64-w64-mingw32")
    for place in (os.path.join(gcc, os.listdir(gcc)[0]), os.path.join(folder, "x86_64-w64-mingw32/bin")):
        for name in own:
            shutil.copyfile(os.path.join(folder, "bin", name), os.path.join(place, name))


mode, *rest = sys.argv[1:]
if mode == "list":
    listed(*rest)
elif mode == "unpack":
    folder, archive = rest
    unpack(archive, folder, LIBRARY.fullmatch)
    name = re.sub(r"-[^-]+-[^-]+-any\.pkg\.tar\.zst$", "", os.path.basename(archive)).removeprefix(PREFIX)
    with open(os.path.join(folder, "facts.json"), "x", encoding="utf-8") as file:
        json.dump(facts(folder, name), file, indent=1)
else:
    compiler(rest[0], rest[1:])
