# Whether a formula says exactly that a graph has a proper coloring with at most k colors, where the variable (v-1)*k+c says that
# vertex number v has the color c. The vertices have their numbers from 1 on in the order in which they are listed. The formula has
# to consist of these clauses, in any order and as often as somebody likes:
#
#   for each vertex that it has one of the k colors, also if k is 0 and that is the clause without literals,
#   for each edge and each color that not both ends have it,
#   and for each vertex either all or none of those that say of two colors that it does not have both.
#
# Then both have a solution or none has. From a coloring one gets a solution: the variable of each vertex and its color is true, and
# no other. From a solution one gets a coloring: each vertex takes one of the colors that are true for it. Nothing here
# depends on whether there is one.


def once(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise Odd("a name stands there twice")
    return found


def is_whole(number):
    return type(number) is int


def is_name(one):
    return is_whole(one) or type(one) is str


def graph_of(file):
    """How many vertices there are, the number of each edge by its two ends, and k. The same rules as for a coloring."""

    def no(word):
        raise Odd(word + " is no number")

    text = file.read((64 << 20) + 1)
    if len(text) > 64 << 20:
        raise Odd("the graph is longer than 64 MiB")
    try:
        graph = json.loads(text.decode("utf-8"), object_pairs_hook=once, parse_constant=no)
    except (ValueError, RecursionError):
        raise Odd("the graph is no JSON") from None
    if type(graph) is not dict or set(graph) != {"vertices", "edges", "k"}:
        raise Odd("the graph needs exactly vertices, edges and k")
    vertices, edges, k = graph["vertices"], graph["edges"], graph["k"]
    if type(vertices) is not list or not all(map(is_name, vertices)):
        raise Odd("vertices are whole numbers or texts in a list")
    place = {one: at for at, one in enumerate(vertices)}
    if len(place) != len(vertices):
        raise Odd("a vertex stands there twice")
    if not is_whole(k) or not 0 <= k <= 10**9:
        raise Odd("k is a whole number from 0 to 1000000000")
    if type(edges) is not list:
        raise Odd("edges are a list")
    number = {}
    for edge in edges:
        if type(edge) is not list or len(edge) != 2 or not all(map(is_name, edge)):
            raise Odd("an edge is a list of two vertices")
        if edge[0] not in place or edge[1] not in place:
            raise Odd("an edge has an end that is no vertex")
        one, other = sorted((place[edge[0]], place[edge[1]]))
        if one == other:
            raise Odd("an edge joins a vertex with itself")
        # The same edge can stand there twice, also in the other direction.
        number.setdefault((one, other), len(number))
    return len(vertices), number, k


def look(formula, vertices, edges, k):
    """What is wrong with the formula, or nothing. It comes from its first clause to its last, or it raises."""
    variables, count = header(formula)
    size = {"variables": variables, "clauses": count}
    every = clauses(formula, variables, count)
    # So many different clauses it has at least. This also keeps the tables below smaller than the formula.
    needed = len(edges) * k + (vertices if k else min(vertices, 1))
    pairs = k * (k - 1) // 2
    if variables != vertices * k:
        why = f"it has {variables} variables, and {vertices} vertices with {k} colors need {vertices * k}"
    elif count < needed:
        why = f"it has {count} clauses, and at least {needed} are needed"
    else:
        why = ""
    if why:
        for _ in every:
            pass
        return why, size
    has_color, differs, single = bytearray(vertices), bytearray(len(edges) * k), {}
    for at, clause in enumerate(every, 1):
        if why:
            continue
        if not clause:
            is_known = k == 0 and vertices > 0
            has_color = bytearray(b"\1") * vertices if is_known else has_color
        elif clause[0] > 0:
            # All colors of one vertex.
            vertex = (clause[0] - 1) // k
            is_known = sorted(clause) == list(range(vertex * k + 1, vertex * k + k + 1))
            if is_known:
                has_color[vertex] = 1
        elif len(clause) == 2 and clause[1] < 0:
            (one, first), (other, second) = sorted(divmod(-literal - 1, k) for literal in clause)
            edge = edges.get((one, other)) if first == second else None
            is_known = edge is not None or one == other and first != second
            if edge is not None:
                differs[edge * k + first] = 1
            elif is_known:
                if one not in single:
                    if (len(single) + 1) * pairs > count:
                        why = "for some vertex only some of the clauses say that it has no two colors"
                        continue
                    single[one] = bytearray(pairs)
                single[one][second * (second - 1) // 2 + first] = 1
        else:
            is_known = False
        if not is_known:
            why = f"clause {at} is none of those that it should have"
    if why:
        return why, size
    if 0 in has_color:
        return f"no clause says that vertex number {has_color.index(0) + 1} has a color", size
    if 0 in differs:
        edge, color = divmod(differs.index(0), k)
        one, other = next(ends for ends, number in edges.items() if number == edge)
        ends = f"vertices number {one + 1} and {other + 1}"
        return f"no clause says that {ends} do not both have the color {color + 1}", size
    for vertex, said in single.items():
        if 0 in said:
            return f"for vertex number {vertex + 1} only some of the clauses say that it has no two colors", size
    return "", size


def check(problem, witness):
    vertices, edges, k = graph_of(problem)
    why, size = look(witness, vertices, edges, k)
    return ("rejected" if why else "accepted"), why, size | {"vertices": vertices, "edges": len(edges), "k": k}


sys.exit(run(check))
