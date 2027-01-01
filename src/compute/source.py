"""Unpacks the source code of something as GitHub hands it out, and says what it is. This runs in the sandbox.

source.py <archive> <folder> <commit or -> <most bytes> <most files>
"""

import json
import os
import re
import sys
import tarfile

LARGE, OTHER = 3, 4
# What Windows takes for a device, whatever comes after the dot.
DEVICE = re.compile(r"(con|prn|aux|nul|com[\d¹²³]|lpt[\d¹²³])(\..*)?", re.I)
ODD = re.compile(r'[<>:"|?*\\\x00-\x1f\x7f]')
TERMS = re.compile(r"(licen[cs]es/.+|(.*[/._-])?(un)?(licen[cs]es?|copying|copyright|notice)\d*([._-][^/]*)?)", re.I)
# Such as a script that looks for licenses.
CODE = re.compile(r".*\.(c|cc|cpp|cxx|h|hh|hpp|py|js|ts|sh|pl|rb|rs|go|java|cs|m4|cmake|in|json|ya?ml|xml|bat|ps1)", re.I)


def fits(name, folder):
    """Whether Windows and the compiler can do something with a file that is called like this."""
    parts = name.split("/")
    # What is no text has these in the place of its bytes.
    return not re.search("[\ud800-\udfff]", name) and len(folder) + len(name) < 250 and all(
        part and part[-1] not in " ." and not DEVICE.fullmatch(part) and not ODD.search(part) for part in parts
    ) and parts[-1].lower() != "version"  # The compiler would take this for the header <version>.


def write(path, text):
    """Whether there is a place for it. There is none if a folder is called like a file, and to Windows `BUILD` is `build`."""
    try:
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "xb") as file:
            file.write(text)
    except (FileExistsError, FileNotFoundError, NotADirectoryError, PermissionError):
        return False
    return True


def main():
    archive, folder, commit, most_bytes, most_files = sys.argv[1:]
    out = os.path.join(folder, "tree")
    os.mkdir(out)
    seen, taken, links, left_out, bytes_left = set(), {}, [], 0, int(most_bytes)
    with tarfile.open(archive, "r:gz") as tar:
        found = tar.pax_headers.get("comment", "")
        if not re.fullmatch(r"[0-9a-f]{40}", found) or commit not in ("-", found):
            sys.exit(OTHER)
        for member in tar:
            name = member.name.partition("/")[2]
            if member.isdir() or not name:
                continue
            if name.lower() in seen or not fits(name, out):
                left_out += 1
                continue
            seen.add(name.lower())
            if member.issym():
                links.append((name, os.path.normpath(os.path.join(os.path.dirname(name), member.linkname)).replace("\\", "/")))
                continue
            if not member.isreg():
                left_out += 1
                continue
            bytes_left -= member.size
            if bytes_left < 0 or len(seen) > int(most_files):
                sys.exit(LARGE)
            text = tar.extractfile(member).read()
            if write(os.path.join(out, *name.split("/")), text):
                taken[name] = len(text)
            else:
                left_out += 1
        # A damaged part in the middle looks like the end. After that there is nothing, and only there can somebody tell whether
        # all of it has come.
        tar.fileobj.seek(tar.offset)
        while rest := tar.fileobj.read(1 << 20):
            if rest.strip(b"\0"):
                sys.exit(OTHER)
    # A link to another file of the same code is a copy of it here. There is no other one.
    copies = []
    for name, to in links:
        if to in taken and taken[to] <= bytes_left:
            with open(os.path.join(out, *to.split("/")), "rb") as file:
                text = file.read()
            if write(os.path.join(out, *name.split("/")), text):
                bytes_left -= len(text)
                copies.append(name)
                continue
        left_out += 1
    terms = [name for name in [*taken, *copies] if TERMS.fullmatch(name) and not CODE.fullmatch(name)]
    terms.sort(key=lambda name: (name.count("/"), name))
    about = {"commit": found, "terms": terms[:20], "left_out": left_out}
    with open(os.path.join(folder, "about.json"), "x", encoding="utf-8") as file:
        json.dump(about, file)


main()
