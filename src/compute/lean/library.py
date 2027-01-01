"""Unpacks parts of Mathlib: python library.py LEANTAR PARTS FOLDER SCRATCH FIRST LAST

PARTS has files as the cache of Mathlib keeps them. Those from FIRST up to LAST, in the order of their names, get unpacked into
FOLDER. What only editors, compilers and the build of Mathlib need stays in SCRATCH. This runs in the sandbox.
"""
import json
import os
import subprocess
import sys

KINDS = (".olean", ".olean.server", ".olean.private", ".ir", ".ir.sig")
BUILT = os.path.join(".lake", "build", "lib", "lean")


def main(leantar, parts, folder, scratch, first, last):
    names = sorted(name for name in os.listdir(parts) if name.endswith(".ltar"))[int(first):int(last)]
    # It says nothing about where a part comes from. Lemma has compared each of them with its SHA-256.
    words = [leantar, "-x", "-f", "-C", scratch, "--jobs", "4", "-j", "-"]
    paths = json.dumps([os.path.join(parts, name) for name in names]).encode()
    subprocess.run(words, input=paths, stdout=subprocess.DEVNULL, check=True)
    packages = os.path.join(scratch, ".lake", "packages")
    others = os.listdir(packages) if os.path.isdir(packages) else []
    for root in [os.path.join(scratch, BUILT)] + [os.path.join(packages, name, BUILT) for name in others]:
        for above, _, files in os.walk(root):
            needed = [name for name in files if name.endswith(KINDS)]
            # No two packages have the same module, so they fit into one folder.
            to = os.path.join(folder, os.path.relpath(above, root))
            if needed:
                os.makedirs(to, exist_ok=True)
            for name in needed:
                os.rename(os.path.join(above, name), os.path.join(to, name))


main(*sys.argv[1:])
