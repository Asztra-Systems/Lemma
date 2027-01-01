"""Checks a proper coloring of a graph. Lemma starts this with a file for the graph and one for the coloring. Both are data that
nobody has looked at before. It says what it has read, by hash, and what it has found, in one line and by its exit code."""
import hashlib, json, sys

MOST = 64 << 20


class Odd(Exception):
    pass


def read(path):
    with open(path, "rb") as file:
        text = file.read(MOST + 1)
    if len(text) > MOST:
        raise Odd("a file is longer than 64 MiB")
    return text


def once(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise Odd("a name stands there twice")
    return found


def parse(text):
    def no(word):
        raise Odd(word + " is no number")

    try:
        return json.loads(text.decode("utf-8"), object_pairs_hook=once, parse_constant=no)
    except (ValueError, RecursionError):
        raise Odd("a file is no JSON") from None


def is_whole(number):
    return type(number) is int


def check(graph, coloring):
    if type(graph) is not dict or set(graph) != {"vertices", "edges", "k"}:
        raise Odd("the graph needs exactly vertices, edges and k")
    vertices, edges, k = graph["vertices"], graph["edges"], graph["k"]
    if type(vertices) is not list or not all(is_whole(one) or type(one) is str for one in vertices):
        raise Odd("vertices are whole numbers or texts in a list")
    place = {one: at for at, one in enumerate(vertices)}
    if len(place) != len(vertices):
        raise Odd("a vertex stands there twice")
    if not is_whole(k) or not 0 <= k <= 10**9:
        raise Odd("k is a whole number from 0 to 1000000000")
    if type(edges) is not list:
        raise Odd("edges are a list")
    for edge in edges:
        # A list or an object cannot be looked up at all.
        if type(edge) is not list or len(edge) != 2 or not all(is_whole(one) or type(one) is str for one in edge):
            raise Odd("an edge is a list of two vertices")
        if edge[0] not in place or edge[1] not in place:
            raise Odd("an edge has an end that is no vertex")
        if edge[0] == edge[1]:
            raise Odd("an edge joins a vertex with itself")
    # The same edge can stand there twice, also in the other direction.
    ends = ((place[one], place[other]) for one, other in edges)
    size = {"vertices": len(vertices), "edges": len({min(a, b) * len(vertices) + max(a, b) for a, b in ends}), "k": k}
    if type(coloring) is not dict or not {"colors"} <= set(coloring) <= {"colors", "k"}:
        raise Odd("the coloring needs colors")
    colors = coloring["colors"]
    if not is_whole(coloring.get("k", k)) or coloring.get("k", k) != k or type(colors) is not list:
        raise Odd("the coloring is for another k, or its colors are no list")
    if len(colors) != len(vertices):
        return "rejected", f"{len(colors)} colors for {len(vertices)} vertices", size
    for at, color in enumerate(colors):
        if not is_whole(color) or not 1 <= color <= k:
            return "rejected", f"the color at place {at + 1} is none from 1 to {k}", size
    for at, (one, other) in enumerate(edges):
        if colors[place[one]] == colors[place[other]]:
            return "rejected", f"both ends of edge {at + 1} have the same color", size
    return "accepted", "", size


def run(problem, witness):
    texts = [read(problem), read(witness)]
    said = {"problem": hashlib.sha256(texts[0]).hexdigest(), "witness": hashlib.sha256(texts[1]).hexdigest()}
    try:
        said["verdict"], said["why"], size = check(*map(parse, texts))
        said.update(size)
    except Odd as odd:
        said["verdict"], said["why"] = "malformed", str(odd)
    print(json.dumps(said))
    return {"accepted": 40, "rejected": 41, "malformed": 42}[said["verdict"]]


sys.exit(run(*sys.argv[1:]))
