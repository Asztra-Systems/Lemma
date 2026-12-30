"""Runs a program of the model as the main module. Lemma starts this with the program and the place for a record."""
import sys


def run(source, record):
    import linecache, os, types

    name = "program.py"
    main = types.ModuleType("__main__")
    main.__file__ = name
    sys.modules["__main__"] = main
    sys.argv[:] = [name]
    # What earlier programs have left can be imported, but never in place of a module of Python.
    sys.path.append(os.getcwd())
    try:
        with open(source, encoding="utf-8") as file:
            text = file.read()
        # So a traceback shows the lines of the program without saying where on this computer it is.
        linecache.cache[name] = (len(text), None, text.splitlines(True), name)
        exec(compile(text, name, "exec"), main.__dict__)
        return 0
    except SystemExit:
        raise
    except BaseException as error:
        import json, traceback

        trace = error.__traceback__
        while trace and trace.tb_frame.f_code.co_filename != name:
            trace = trace.tb_next
        with open(record, "x", encoding="utf-8") as file:
            is_memory = isinstance(error, MemoryError) and not error.args
            json.dump({"exception": type(error).__name__, "is_memory": is_memory}, file)
        traceback.print_exception(type(error), error, trace)
        return 1


sys.exit(run(*sys.argv[1:]))
