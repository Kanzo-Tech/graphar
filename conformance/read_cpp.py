"""GraphAr's own C++ library opens what graphar-parquet wrote.

The reader is `graphar` on PyPI (0.13.0.dev1): pybind11 bindings over GraphAr's C++ library
(`libgraphar.so`, Arrow C++ 22), so the YAML goes through mini-yaml and every chunk, count and
offset file through C++'s readers. Its `property()` returns `int64` and `string` values only, so
those are compared; for the other types `IsValid` is, which makes C++ decode the chunk with its
own type dispatch (`TryToCastToAny`, `graph_reader.cc`) — a type it does not hold throws.

The expected values are `crates/graphar-parquet/tests/sample/mod.rs`, restated: this file is the
oracle, so it does not read them from the writer it checks.

    python conformance/read_cpp.py conformance

Three kinds of graph are under it. `sample` is opened and read. `rdf/{shacl,shexc,shexj}`, what
graphar-rdf wrote from `people.ttl` and each of its shape documents, is opened and read too: it
declares no user-defined type, a language-tagged string being a `string` column per language
(`nick_en`, `nick_es`) and an `xsd:gYear` its lexical form, so C++ opens it whole. `user_defined` has a property typed
`data_type: langString` with `cardinality: set`, `langString` being declared by the graph's version,
`gar/v1 (langString)`; on disk one Parquet `LIST<STRUCT<value: STRING, lang: STRING>>`: the
specification allows it ("GraphAr also supports the user-defined data types, which can be used to
represent complex data structures, such as the struct, map, and union types", format.md,
"Property Data Types"), and C++ v0.13.0 does not. Its `DataType::TypeNameToDataType` (`types.cc`)
throws "Unsupported data type" on any name outside a fixed list, so `GraphInfo::Load` fails for the
whole graph: not a skipped column, not an unreadable chunk. The check below expects exactly that,
so the day C++ opens such a graph this fails and says so.
"""

import os
import shutil
import sys
import tempfile

import graphar
from graphar._core import AdjListType

PERSONS = ["ana", "bo", "cy", "di", "ed", "flo", "gus"]
KNOWS = [(0, 1), (2, 6), (0, 2), (6, 5), (1, 2), (0, 6), (6, 0), (1, 0)]
CREATED = [(6, 2), (0, 0), (2, 1), (6, 0)]


def check(what, got, expected):
    if got != expected:
        sys.exit(f"{what}: C++ read {got!r}, expected {expected!r}")
    print(f"ok  {what}")


def valid(vertex, names):
    return [vertex.IsValid(n) for n in names]


def sample(path):
    g = graphar.GraphInfo.load(os.path.abspath(path))
    check("graph is validated", g.is_validated(), True)
    check("graph name", g.get_name(), "sample")
    # No `prefix` written: C++ defaults it to the graph document's directory.
    check("prefix", g.get_prefix(), os.path.dirname(os.path.abspath(path)) + "/")
    check("vertex types", [v.get_type() for v in g.get_vertex_infos()], ["person", "software", "nickname"])
    check("edge types", [(e.get_src_type(), e.get_edge_type(), e.get_dst_type()) for e in g.get_edge_infos()],
          [("person", "knows", "person"), ("person", "created", "software")])
    check("extra_info", g.get_extra_info(), {"written_by": "graphar-parquet"})
    person = g.get_vertex_info("person")
    check("person primary key", [person.is_primary_key("id"), person.is_primary_key("name")], [True, False])
    check("person nullable", [person.is_nullable_key(n) for n in ["name", "age"]], [False, True])

    persons = graphar.VerticesCollection.Make(g, "person")
    check("person count", persons.size(), 7)
    rows = [(v.id(), v.property("id"), v.property("name"), valid(v, ["age", "born", "active"])) for v in persons]
    nulls = [[True] * 3, [True] * 3, [False, True, True], [True, False, True], [True, True, False],
             [True] * 3, [True] * 3]
    check("person rows", rows, [(i, 100 + i, PERSONS[i], nulls[i]) for i in range(7)])

    software = graphar.VerticesCollection.Make(g, "software")
    check("software rows", [(v.id(), v.property("id"), v.property("name"), valid(v, ["price", "released"]))
                            for v in software],
          [(0, 900, "lop", [True, True]), (1, 901, "ripple", [False, True]), (2, 902, "nebula", [True, False])])
    check("released, a timestamp, read as int64 milliseconds",
          [v.property("released") for v in software if v.IsValid("released")], [1_700_000_000_123, 0])

    nickname = graphar.VerticesCollection.Make(g, "nickname")
    check("nickname rows (no primary key)", [(v.property("src"), v.property("value")) for v in nickname],
          [(0, "annie"), (0, "an"), (3, "dee")])

    knows_by_src = sorted(KNOWS, key=lambda e: e[0])  # stable, as the writer sorts
    knows_by_dst_part = sorted(KNOWS, key=lambda e: e[1] // 3)
    for adj, expected in [(AdjListType.ordered_by_source, knows_by_src),
                          (AdjListType.unordered_by_dest, knows_by_dst_part)]:
        edges = graphar.EdgesCollection.Make(g, "person", "knows", "person", adj)
        check(f"knows {adj.name} count", edges.size(), len(KNOWS))
        check(f"knows {adj.name} edges", [(e.source(), e.destination(), e.IsValid("weight")) for e in edges],
              [(s, d, True) for s, d in expected])

    created = graphar.EdgesCollection.Make(g, "person", "created", "software", AdjListType.ordered_by_source)
    check("created edges", [(e.source(), e.destination()) for e in created], sorted(CREATED, key=lambda e: e[0]))
    # `find_src` reads the offset chunk of the source's part.
    it = created.find_src(6, created.begin())
    check("created find_src(6) through the offsets", (it.source(), it.destination()), (6, 2))


def rdf(root):
    """The RDF graphs: every column of a standard type, read by C++ in every type it holds."""
    for syntax in ["shacl", "shexc", "shexj"]:
        g = graphar.GraphInfo.load(os.path.abspath(os.path.join(root, "rdf", syntax, "graph.graph.yml")))
        check(f"rdf/{syntax} is validated", g.is_validated(), True)
        check(f"rdf/{syntax} vertex types", [v.get_type() for v in g.get_vertex_infos()], ["Organization", "Person"])
        person = g.get_vertex_info("Person")
        names = [p.name for pg in person.get_property_groups() for p in pg.get_properties()]
        check(f"rdf/{syntax} Person columns", names,
              ["subject", "name", "active", "age", "born", "graduated", "height", "homepage", "joined",
               "motto_en", "nick_en", "nick_es", "seen", "tag", "name_2"])
        persons = graphar.VerticesCollection.Make(g, "Person")
        # `IsValid` on every column makes C++ decode each in its own type; a type it does not hold throws.
        check(f"rdf/{syntax} Person rows, the year and the tagged text as text",
              [(v.property("subject"), v.property("graduated"), v.property("motto_en"), len(valid(v, names)))
               for v in persons],
              [("https://example.org/alice", "2012", "Curiouser", 15), ("https://example.org/bob", "", "", 15),
               ("https://example.org/carol", "", "", 15), ("https://example.org/dave", "0999", "", 15)])
        organizations = graphar.VerticesCollection.Make(g, "Organization")
        check(f"rdf/{syntax} Organization rows",
              [(v.property("subject"), v.property("name_en")) for v in organizations],
              [("https://example.org/acme", "ACME")])
        knows = graphar.EdgesCollection.Make(g, "Person", "knows", "Person", AdjListType.ordered_by_source)
        check(f"rdf/{syntax} knows", [(e.source(), e.destination()) for e in knows], [(0, 1), (0, 2), (1, 0), (2, 3)])


def refused(graph, what, message):
    try:
        graphar.GraphInfo.load(os.path.abspath(graph))
    except RuntimeError as e:
        check(what, str(e), message)
        return
    sys.exit(f"{what}: C++ opened the graph; the specification-conformant reading now holds, "
             "update the conformance case")


def user_defined(root):
    graph = os.path.join(root, "user_defined", "user_defined.graph.yml")
    refused(graph, "C++ on langString, declared by the version, with cardinality set",
            "Unsupported data type langString")
    # Controls on a copy: the refusal is C++'s list of type names, not the cardinality and not the
    # version's declaration. `time` is a type the specification lists and C++ refuses the same way.
    with tempfile.TemporaryDirectory() as tmp:
        copy = os.path.join(tmp, "g")
        shutil.copytree(os.path.join(root, "user_defined"), copy)
        vertex = os.path.join(copy, "concept.vertex.yml")
        original = open(vertex).read()
        open(vertex, "w").write(original.replace("data_type: langString", "data_type: string"))
        g = graphar.GraphInfo.load(os.path.join(copy, "user_defined.graph.yml"))
        check("C++ on string with cardinality set loads", g.get_vertex_info("concept").get_property_cardinality("labels").name, "SET")
        open(vertex, "w").write(original.replace("data_type: langString", "data_type: time"))
        refused(os.path.join(copy, "user_defined.graph.yml"), "C++ on time", "Unsupported data type time")


def full_part():
    """A part of an adjacency list holding exactly `chunk_size` edges, written by C++ and read by C++.

    The specification bounds a chunk at `chunk_size` edges and says nothing of a part whose last
    chunk is full ("Edge Chunks", format.md), so such a part is one chunk and no other. C++ v0.13.0
    writes it so (`EdgesBuilder`: `part0/chunk0`, `edge_count0` = 2), and its own iteration then
    reads past it: `EdgeIter`, on leaving a full chunk, opens the part's next chunk, which does not
    exist, instead of the next part. `size()` and the offsets are right; only the walk fails. The
    graph is C++'s own, so the defect is the reader's and not a writer's: graphar-parquet writes the
    same files (E17, `rdf-bench/partitioned`). The check expects the failure, so the day C++ walks
    the whole graph this fails and says so.
    """
    with tempfile.TemporaryDirectory() as d:
        open(f"{d}/g.graph.yml", "w").write(
            "name: g\nvertices:\n  - person.vertex.yml\nedges:\n  - person_knows_person.edge.yml\nversion: gar/v1\n")
        open(f"{d}/person.vertex.yml", "w").write(
            "type: person\nchunk_size: 4\nprefix: vertex/person/\nproperty_groups:\n  - properties:\n"
            "      - name: id\n        data_type: int64\n        is_primary: true\n    file_type: parquet\n"
            "    prefix: id/\nversion: gar/v1\n")
        open(f"{d}/person_knows_person.edge.yml", "w").write(
            "src_type: person\nedge_type: knows\ndst_type: person\nchunk_size: 2\nsrc_chunk_size: 4\n"
            "dst_chunk_size: 4\ndirected: true\nprefix: edge/person_knows_person/\nadj_lists:\n"
            "  - ordered: true\n    aligned_by: src\n    file_type: parquet\nversion: gar/v1\n")
        g = graphar.GraphInfo.load(f"{d}/g.graph.yml")
        vertices = graphar.VerticesBuilder.Make(g, "person")
        for i in range(8):
            v = graphar.BuilderVertex()
            v.AddProperty("id", i)
            vertices.AddVertex(v)
        vertices.Dump()
        edges = [(0, 1), (0, 2), (4, 5)]  # part 0 exactly one full chunk, part 1 one edge
        builder = graphar.EdgesBuilder.Make(g, "person", "knows", "person", AdjListType.ordered_by_source, 8)
        for s, t in edges:
            builder.AddEdge(graphar.BuilderEdge(s, t))
        builder.Dump()
        part0 = f"{d}/edge/person_knows_person/ordered_by_source/adj_list/part0"
        check("C++ writes a full part as one chunk", sorted(os.listdir(part0)), ["chunk0"])
        collection = graphar.EdgesCollection.Make(g, "person", "knows", "person", AdjListType.ordered_by_source)
        check("C++ counts the edges of a full part", collection.size(), 3)
        walked = []
        try:
            for e in collection:
                walked.append((e.source(), e.destination()))
        except Exception as e:
            check("C++ walks a full part, then reads past it", (walked, "Could not read schema" in str(e)),
                  (edges[:2], True))
            return
        sys.exit(f"C++ walked {walked!r} past a full part; its EdgeIter is fixed, update the conformance case")


def main(root):
    sample(os.path.join(root, "sample", "sample.graph.yml"))
    rdf(root)
    user_defined(root)
    full_part()


if __name__ == "__main__":
    main(sys.argv[1])
