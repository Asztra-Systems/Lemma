# Whether a solution makes every clause of a formula true. It has the form that solvers print: `s SATISFIABLE`, then lines with `v`
# and the literals that are true, and a 0 at the end. The first line and each `v` can be missing.
#
# Only what the solution names counts. A variable without a value can have either one, so no clause is true because of it: the
# solution is right without it, or it is refused.

LONGEST = 64 << 20


def named(file, variables):
    """For each literal whether the solution calls it true. That of -1 is the last one."""
    text = file.read(LONGEST + 1)
    if len(text) > LONGEST:
        raise Odd("the solution is longer than 64 MiB")
    is_true, is_over, why = bytearray(2 * variables + 1), False, ""
    for line in text.split(b"\n"):
        line = line.removesuffix(b"\r")
        if not line.strip() or line.startswith(b"c") or line == b"s SATISFIABLE":
            continue
        some = numbers(line[1:] if line.startswith((b"v ", b"v\t")) else line)
        if is_over or 0 in some[:-1]:
            raise Odd("the solution goes on after its 0")
        is_over = some[-1:] == [0]
        for literal in some[: len(some) - is_over]:
            if not -variables <= literal <= variables:
                # It can still make every clause true. It is a solution of some other formula, or one of no formula.
                raise Odd(f"the solution has the literal {literal}, and the formula has {variables} variables")
            if is_true[-literal]:
                why = why or f"it has {literal} and its opposite"
            else:
                is_true[literal] = 1
    if not is_over:
        raise Odd("the solution has no 0 at its end")
    return is_true, why


def check(formula, solution):
    variables, count = header(formula)
    if variables > VARIABLES:
        raise Odd(f"a formula has at most {VARIABLES} variables here")
    is_true, why = named(solution, variables)
    value = is_true.__getitem__
    for at, clause in enumerate(clauses(formula, variables, count), 1):
        if not why and not any(map(value, clause)):
            why = f"clause {at} has no true literal"
            open_ = next((abs(one) for one in clause if not is_true[-one]), None)
            if open_ is not None:
                why += f", and the solution does not say what variable {open_} is"
    size = {"variables": variables, "clauses": count}
    return ("rejected" if why else "accepted"), why, size


sys.exit(run(check))
