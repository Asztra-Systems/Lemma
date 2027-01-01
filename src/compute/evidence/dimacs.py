"""The first part of each checker of Lemma that reads a formula in the DIMACS form. Lemma starts it with two files. Both are data
that nobody has looked at before, and a formula is never in the memory as a whole. It says what it has read, by hash, and what it
has found, in one line and by its exit code."""
import hashlib, io, json, re, sys

# As for every formula of Lemma. A number is a literal, or the 0 at the end of a clause.
VARIABLES, NUMBERS = 2_000_000, 1 << 24
PIECE = 1 << 16
HEADER = re.compile(rb"[ \t]*p[ \t]+cnf[ \t]+(0|[1-9][0-9]{0,18})[ \t]+(0|[1-9][0-9]{0,18})[ \t]*(\r?\n)?")
PLAIN = re.compile(rb"[-0-9 \t]*(\r?\n)?")
# There is one way to write a number.
STRANGE = re.compile(rb"-0|(?<![0-9])0[0-9]")


class Odd(Exception):
    pass


class Seen(io.RawIOBase):
    """A file with the hash of everything that somebody has read of it."""

    def __init__(self, path):
        self.file, self.hash = open(path, "rb", buffering=0), hashlib.sha256()

    def readable(self):
        return True

    def readinto(self, place):
        count = self.file.readinto(place)
        self.hash.update(memoryview(place)[:count])
        return count


def numbers(text):
    if not PLAIN.fullmatch(text) or STRANGE.search(text):
        raise Odd("there is something else than numbers")
    try:
        return list(map(int, text.split()))
    except ValueError:
        raise Odd("there is something else than numbers") from None


def is_comment(line, file):
    """Also reads the rest of it. It can be long."""
    if not line.lstrip(b" \t").startswith(b"c"):
        return False
    while line and not line.endswith(b"\n"):
        line = file.readline(PIECE)
    return True


def header(file):
    while line := file.readline(PIECE):
        if line.strip() and not is_comment(line, file):
            if found := HEADER.fullmatch(line):
                return int(found[1]), int(found[2])
            break
    raise Odd("a formula begins with `p cnf`, the number of variables and that of clauses")


def lines(file):
    """The numbers after the header, some at a time. A line can be as long as the file."""
    rest, is_new = b"", True
    while line := file.readline(PIECE):
        if is_new and is_comment(line, file):
            continue
        line, is_new = rest + line, line.endswith(b"\n")
        end = len(line) if is_new else max(line.rfind(b" "), line.rfind(b"\t")) + 1
        rest = line[end:]
        if len(rest) > 100:
            raise Odd("a word is too long for a number")
        yield numbers(line[:end])
    yield numbers(rest)


def clauses(file, variables, count):
    """The clauses, each as the list of its literals. Whoever has not come to the end does not know whether this is a formula."""
    if variables > VARIABLES:
        raise Odd(f"a formula has at most {VARIABLES} variables here")
    clause, found, seen = [], 0, 0
    for some in lines(file):
        seen += len(some)
        if seen > NUMBERS:
            raise Odd(f"a formula has at most {NUMBERS} numbers here")
        if some and (min(some) < -variables or max(some) > variables):
            raise Odd("there is a literal of a variable that the header does not have")
        start = 0
        for _ in range(some.count(0)):
            end = some.index(0, start)
            clause += some[start:end]
            yield clause
            clause, start, found = [], end + 1, found + 1
        clause += some[start:]
    if clause:
        raise Odd("the last clause has no 0 at its end")
    if found != count:
        raise Odd(f"the header announces {count} clauses, and there are {found}")


def run(check):
    paths = sys.argv[1:]
    files = [io.BufferedReader(Seen(path), 1 << 20) for path in paths]
    said = {}
    try:
        said["verdict"], said["why"], size = check(*files)
        said.update(size)
    except Odd as odd:
        said["verdict"], said["why"] = "malformed", str(odd)
    for role, file in zip(("problem", "witness"), files):
        while file.read(1 << 20):
            pass
        said[role] = file.raw.hash.hexdigest()
    print(json.dumps(said))
    return {"accepted": 40, "rejected": 41, "malformed": 42}[said["verdict"]]


