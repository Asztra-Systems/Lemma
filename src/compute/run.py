"""Runs a program of the model as the main module. Lemma starts this with the program, what it is called, its home, the place for a
record, the list of the folders with packages, and whatever the program itself gets."""
import sys


def run(source, name, home, record, packages, *files):
    import os, sitecustomize, types

    main = types.ModuleType("__main__")
    main.__file__ = name
    # By this name the processes of `multiprocessing` find it. Without that they fail and are started again, for ever.
    main.__spec__ = type(sys.__spec__)("lemma_program", None)
    sys.modules["__main__"] = main
    sys.argv[:] = [name, *files]
    # Numerical libraries start a thread for each processor, and each of those takes memory. A program can ask for more.
    for library in ("OPENBLAS", "OMP", "MKL", "BLIS", "NUMEXPR", "NUMBA"):
        os.environ[library + "_NUM_THREADS"] = "2"
    os.environ["LOKY_MAX_CPU_COUNT"] = "2"
    # Otherwise it asks the desktop where to put them.
    os.environ["NUMBA_CACHE_DIR"] = os.path.join(os.environ["TEMP"], "numba")
    # Python and some packages rely on these, and there is nothing in them that belongs to the user.
    os.environ["PATH"] = os.path.join(os.environ["SYSTEMROOT"], "System32")
    os.environ["PROCESSOR_ARCHITECTURE"] = "AMD64"
    os.environ["WINDIR"] = os.environ["SYSTEMROOT"]
    # The home of whoever this is. Some packages do not start without one.
    os.environ["USERPROFILE"] = home
    # Nothing in here can show a figure, and looking for fonts takes a second that one question should pay once. With this dot
    # nobody takes the folder for the package.
    os.environ["MPLBACKEND"] = "agg"
    os.environ["MPLCONFIGDIR"] = os.path.join(home, ".matplotlib")
    # These are no site directories, so nothing in them runs before somebody imports it.
    with open(packages, encoding="utf-8") as file:
        folders = file.read().splitlines()
    sitecustomize.use(folders)
    # For every other Python that the program starts, such as the ones of joblib.
    os.environ["PYTHON_PACKAGES"] = os.pathsep.join(folders)
    # What earlier programs have left can be imported, but never in place of a module of Python or of a package.
    # A file of a folder finds first what lies beside it, as everywhere.
    sys.path += dict.fromkeys([os.path.dirname(os.path.abspath(name)), os.path.dirname(source), os.getcwd()])
    # Saying how a program has ended takes memory, and when it has used up all of it there is no other. Nobody writes to this, so
    # it costs nothing but the right to have it.
    spare = bytes(16 << 20)
    try:
        with open(source, encoding="utf-8") as file:
            text = file.read()
        # With the real name, because some packages look for the file that a function is from.
        exec(compile(text, source, "exec"), main.__dict__)
        return 0
    except SystemExit:
        raise
    except BaseException as error:
        del spare
        import json, traceback

        trace = error.__traceback__
        while trace and trace.tb_frame.f_code.co_filename != source:
            trace = trace.tb_next
        with open(record, "x", encoding="utf-8") as file:
            # Python says the same of a program that is too deeply nested for it. Libraries say more about what they wanted.
            is_deep = bool(error.args) and str(error.args[0]).startswith("Parser stack overflowed")
            is_memory = isinstance(error, MemoryError) and not is_deep
            missing = (getattr(error, "name", None) or "") if isinstance(error, ModuleNotFoundError) else ""
            is_own = missing.split(".")[0] in sys.stdlib_module_names
            json.dump({"exception": type(error).__name__, "is_memory": is_memory, "is_own": is_own}, file)
        # Without memory Python cannot always note where it was, and then fails at that a few times more.
        traceback.print_exception(type(error), error, trace, chain=not is_memory)
        return 1


sys.exit(run(*sys.argv[1:]))
