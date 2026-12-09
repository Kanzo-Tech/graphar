# graphar

Rust crates for [Apache GraphAr](https://graphar.apache.org), the file format for property graphs:
a graph as Parquet (or ORC, CSV, JSON) chunks, described by YAML information files. They implement
the [format specification](https://graphar.apache.org/docs/specification/format), and every crate
builds for `wasm32-unknown-unknown`.

| crate | what it is |
| --- | --- |
| [`graphar-info`](crates/graphar-info) | The information files: `GraphInfo`, `VertexInfo`, `EdgeInfo` and their parts, loaded from and dumped to YAML, and validated. No IO of its own |
| [`graphar-parquet`](crates/graphar-parquet) | The data files in Parquet: vertex chunks, adjacency lists, offsets, edge properties and the count files, written and read through any [`object_store`](https://docs.rs/object_store), each chunk one row group whose Parquet `Statistics` carry its distinct counts. No runtime: its wasm32 build reaches no `tokio` |
| [`graphar-rdf`](crates/graphar-rdf) | RDF in GraphAr: an RDF graph and its shapes (SHACL Core in Turtle, ShEx in ShExC or ShExJ, read by [rudof](https://github.com/rudof-project/rudof)) written as a vertex table per shape (the nodes of that shape) and an edge type per property between shapes, with the RDF reading of those tables as a plan in the mapping algebra of Min Oo and Hartig, written as RML-Core (`mapping.ttl`) and R2RML (`mapping.r2rml.ttl`) by [`rml`](https://github.com/Kanzo-Tech/rml) from its AST. Only a graph that conforms to the closed reading of its shapes is written; `read` gives back the triples written, up to canonical lexical form |
| [`@kanzo-tech/graphar`](packages/graphar) (npm) | `attach`: a graph on a host's DuckDB, read through a `Graph` — its types and their properties with each one's statistics, a vertex, the edges of a type, the edges at a vertex, search, common values, and patterns across types as SQL (`match`, and `reach`, a filter on one type carried to another) — over a catalog of a view per vertex and edge type over the Parquet chunks, and the information files as `graphar_vertex_types`, `graphar_edge_types`, `graphar_properties`, `graphar_extra_info` and `graphar_chunks` (every chunk file, by the name the host resolved it to), and `graphar_column_stats`, each property's nulls, bounds and distinct count combined from its chunks' Parquet `Statistics`. A graph whose document names an RML-Core mapping (every graph `graphar-rdf` writes) is also read as RDF, `graph.rdf`: each type, property and edge type with its IRI, term type and datatype from `mapping.ttl`, its labels from the saved shapes, and `match(pattern)`, a triple pattern as SQL over the views, which `triples(pattern)` runs. Every file is read through the engine. And `@kanzo-tech/graphar/write`: `write(put, { rdf: { shapes, triples, typing } })`, an RDF graph typed by validation or by class and written through `graphar-rdf`'s writer built for wasm32 (`bindings/graphar-rdf`), every file through the host's `put`; the only entry that loads WebAssembly |

They are tested against every information file and the Parquet data of
[incubator-graphar-testing](https://github.com/apache/incubator-graphar-testing), and
[`conformance/`](conformance) holds a graph `graphar-parquet` wrote, which CI opens with GraphAr's
own C++ library (`conformance/read_cpp.py`).

```rust
let graph = graphar_info::GraphInfo::load_file("ldbc_sample.graph.yml")?;
graph.validate()?;
for (file, yaml) in graph.dump()? { /* write it */ }

// a vertex type's chunks from chunk 0 (or one chunk at a time), its count, then the graph's
// documents, the graph document last
let vertex = &graph.vertices[0];
let n = graphar_parquet::write_vertices(&store, &root, vertex, 0, &batches, &options).await?;
graphar_parquet::write_vertex_count(&store, &root, vertex, n).await?;
graphar_parquet::write_info(&store, &root, &graph).await?;
```

## Where this departs from GraphAr's C++ library

The specification comes first, C++ where it is silent, and each departure is commented at the code
with the sentence it follows. The one that matters to a reader is **user-defined types**. The
specification says: "GraphAr also supports the user-defined data types, which can be used to
represent complex data structures, such as the struct, map, and union types" (format.md,
"Property Data Types"), and C++ implements the declaration (`gar/v1 (langString)`) but not the type:
its `DataType::TypeNameToDataType` throws "Unsupported data type" on any name outside a fixed list,
so `GraphInfo::Load` fails for the whole graph. It fails the same way for `time`, which the
specification lists. These crates follow the specification:

- `graphar-info` reads and writes `data_type: langString` with `cardinality: set` and requires the
  version to declare `langString`. The list is the cardinality's: C++'s writer wraps every property
  that is not `single` in an Arrow list, so also writing `list<…>` would wrap it twice.
- `graphar-parquet` takes the Arrow type of each user-defined type from the caller
  (`UserTypes`), because the specification defines none; a column must match it exactly. `langString`
  as `STRUCT<value: STRING, lang: STRING>` is stored as Parquet `LIST<STRUCT<value, lang>>`.
- `@kanzo-tech/graphar` reads the Parquet types as they are (a DuckDB `STRUCT(value VARCHAR, lang
  VARCHAR)[]`), and needs `userTypes` only to type a view that has no rows.

`graphar-info` still carries `time`, which the specification lists; a writer that wants a reader
to open the graph writes such a value as `string`, since neither C++ nor Java accepts `time`.

`conformance/user_defined/` is such a graph and `conformance/read_cpp.py` records what C++ does with
it: it refuses it, and the check fails the day C++ opens it. `conformance/sample/`, which C++ opens
and reads, has no such column.

## RDF

`graphar-rdf` writes an RDF graph that conforms to the closed reading of its shapes (`sh:closed`,
ShEx `CLOSED`): every subject an IRI of exactly one shape, and every triple a value of one of that
shape's properties or an edge to a node of the shape it names, with each property's minimum and
maximum respected. A node's type is the shape it validates against, not its `rdf:type`, which is a
predicate like any other; a shape that fixes it to one class has it written as the triples map's
`rml:class`. A typing gives each subject one shape, and there are two ways to have one, as a checked
and an unchecked constructor:

- **validated**, `validated(shapes, triples)`: rudof's validator (ShEx's `shex_validation`, or
  `shacl`'s, as the document is) validates every subject against every shape, each read closed, and
  types it by the one it validates against; a subject of no shape or of two is refused with the
  shapes it got and why. It guarantees every row validates against its shape, every constraint of
  it, and it costs the validator's price: the whole graph in memory, every subject decided before
  the first is written (4096 focus nodes per SHACL engine and per ShEx shape map). For RDF whose
  origin says nothing of its shapes; the `write` example types this way.
- **assumed**: the producer builds each `Subject`, a subject's triples and the label of its type,
  and guarantees the shape by construction (a typed mapping that made the subject for it). Nothing
  is validated but what placing checks — columns, datatypes, cardinalities (a minimum as well as a
  maximum), references, the class — and it streams.

Both give the stream of `Subject`s that `write` takes, so `write` is the one writer.
`by_class` is not a third typing but a shortcut for the assumed one: it labels each subject with the
shape that fixes its `rdf:type` class, which is sound only when every shape fixes its class and says
nothing beyond what placing checks; otherwise type by validation. Any other graph is refused, with
the subject and the types it was given, the subject and the predicate it lacks, or the first triple
that has no place and why, and is not committed: the information files are written last, and only
once every triple has its place. A literal is stored as its value, so `"031"^^xsd:integer` reads
back as `"31"^^xsd:integer`. The reading is one plan in the mapping algebra of Min Oo and Hartig
(ESWC 2025), which `read` evaluates and which is written twice: as RML-Core, with the language of a
tagged string read per row, and as R2RML, whose language is a constant, with a triples map per
language the column holds. Both delimit every SQL identifier and write standard SQL, and
[`conformance/rml/run.py`](conformance/rml/run.py) runs both in CI through Morph-KGC on DuckDB and
PostgreSQL and RMLMapper on PostgreSQL, against the triples written. One defect of RMLMapper 8.1.0
is explained rather than hidden there: booleans read from PostgreSQL as `t`/`f`. And
[`conformance/rml/algemaploom.py`](conformance/rml/algemaploom.py) checks that AlgeMapLoom
(RMLio/mappingloom-rs) translates `mapping.ttl` into the same plan: a pipeline per triples map, over
its source, writing its triples.

`write` takes the subjects one at a time, in any order, and refuses a subject that comes twice;
`by_class` reads triples grouped by subject (each subject's triples together), `grouped`
groups triples held in memory, subjects in IRI order, and `validated` gives its subjects in IRI order. It streams: each subject's
row is the next of its type, and a chunk is written as soon as it fills, through `graphar-parquet`'s
`write_vertices` and `write_edges` a chunk and a part at a time. It holds what GraphAr's layout
forces: every subject's IRI with its type and row (an adjacency list holds the destination's row,
and an edge may name a subject before its triples arrive), the open chunk of each vertex type, the
edges from each chunk of sources until the chunk is written and all their destinations have
arrived, and one subject's triples. That is O(subjects + types × `chunk_size`) when destinations
come first, and each forward reference holds the part it is in until its destination arrives; an
edge whose destination never does is refused at the end. A row's internal id is its arrival order
within its type. A refused stream leaves the full chunks and parts it wrote, with no count file,
mapping or information file, and nothing deletes them: write into an empty root.

Mapping and shapes are each their own file. The mapping is RML-Core (and R2RML) and says only how
each table and column becomes triples; each vertex type's triples map adds one statement,
`dct:conformsTo` its shape, which generates no triple and is what the producer's typing says of
every row. The writer saves the shape document beside the graph exactly as it read it, as
`shapes.ttl` (SHACL in Turtle), `shapes.shex` (ShExC) or `shapes.shexj` (ShExJ), and the graph
document's `extra_info` names it under the key `shapes`, and `mapping.ttl` under the key `mapping`. Labels and descriptions are the shapes' (`sh:name`, `sh:description`; in ShExJ, `rdfs:label`
and `rdfs:comment` annotations) and are read from there: without shapes there are no labels, and a
consumer shows an IRI's local name. A triples map is named by the GraphAr names it reads:
`<#Person>`, `<#Person/nick>`, `<#Person_knows_Person>`.

`@kanzo-tech/graphar`'s `attach` reads such a graph back: there is one way to attach a graph, and
the file, not the caller, says whether it is RDF. When the graph document's `extra_info` names a
mapping, the `Graph` has `rdf`, and a mapping it names that does not read is refused. It parses the
mapping with N3.js, reads only
the RML-Core subset `graphar-rdf` writes, refuses anything else, and matches each triples map to
its type, column or edge type by its name, never by its SQL. Each vertex type has `iri` (the class
its shape fixes) and `shape`, each property `iri` (the predicate), `termType` and `datatype`, and
each edge type `iri`, each with the `label` and `description` its shapes give. Those come from
`sh:name` and `sh:description` in SHACL, or the `rdfs:label` and `rdfs:comment` annotations in
ShExJ, preferring the untagged literal, then `en`; ShExC gives none, since there is no ShExC parser
here. `match(pattern)` reads the mapping backwards: a triple pattern (subject, predicate, object,
each bound or free) becomes one SQL query over only the triples maps that can make such a triple,
a bound subject or object a filter on its column, with the mapping's table names bound to the
graph's views as the statement's own common table expressions. It composes with any other SQL on
the engine, and `triples(pattern)` runs it and answers RDF/JS quads. Without a pattern it gives
back `people.ttl`'s triples up to canonical lexical form: `conformance/rdf` holds the three graphs
the example writes from it, and CI checks they are exactly what the writer writes today.

`@kanzo-tech/graphar/write` is the other direction, in JavaScript: `write(put, { rdf: { shapes,
triples, typing } }, options)` hands the triples (RDF/JS quads) to `graphar-rdf`'s
writer built for wasm32 as N-Triples, a batch at a time; `typing` is `validated` (rudof's
validator, the graph held in the module's memory, any order of triples) or `byClass` (the shortcut,
triples grouped by subject), and it puts each file through the host's `put` as it is finished
and the graph document last. A host in a browser puts into its storage, and Node into a directory;
`attach` reads the result back with `graph.rdf`. The chunks are Snappy, the codec that builds for
wasm32 without a C compiler. Nothing in the package but `/write` loads WebAssembly, so `attach`
stays a TypeScript module.

## Releasing

A release is a GitHub Release, and its body is the release notes: there is no CHANGELOG. The tag
decides the version and every artifact shares it (`graphar-info`, `graphar-parquet`,
`graphar-rdf`, `@kanzo-tech/graphar`).

1. In one commit, set `version` in every `crates/*/Cargo.toml` and in `packages/*/package.json` (and
   the versions of the path dependencies in the root `Cargo.toml`), then merge it.
2. Publish a GitHub Release tagged `v<version>` on that commit (`v0.1.0-alpha.0`; a prerelease tag
   publishes to npm under its identifier as the dist-tag).
3. `.github/workflows/release.yml` checks the tag against every manifest, runs the whole CI chain on
   the commit, then publishes `graphar-info`, `graphar-parquet` and the npm package.

The repository needs two secrets, `CRATES_IO_TOKEN` (crates.io, publish scopes) and `NPM_TOKEN` (an
npm automation token for `@kanzo-tech`). npm packages are published with provenance.

Licensed under the [Apache License 2.0](LICENSE).
