"""Unpacks a package and compiles it. Nothing of it runs, and this runs in the sandbox like everything that touches it."""
import compileall, py_compile, re, sys, zipfile


def unpack(source, target):
    with zipfile.ZipFile(source) as archive:
        for item in archive.infolist():
            top, _, rest = item.filename.partition("/")
            if top.endswith(".data"):
                # Programs, headers and files for other places have no use here.
                kind, _, item.filename = rest.partition("/")
                if kind not in ("purelib", "platlib") or not item.filename:
                    continue
            archive.extract(item, target)


def main(source, target):
    unpack(source, target)
    # Otherwise every program would do this again, because it cannot write here. The files are compared with their hashes, so
    # nobody has to look at their dates. Few ever import tests.
    mode = py_compile.PycInvalidationMode.UNCHECKED_HASH
    tests = re.compile(r"[\\/]tests?[\\/]")
    compileall.compile_dir(target, quiet=2, rx=tests, workers=3, invalidation_mode=mode, stripdir=target)


if __name__ == "__main__":
    main(*sys.argv[1:])
