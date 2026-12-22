# graphar

**RDF stored as [Apache GraphAr](https://graphar.apache.org) on Parquet.** An RDF graph typed by its
shapes (SHACL or ShEx) is written as a valid GraphAr property graph, a vertex table per shape and an
edge type per property between shapes, together with its RDF reading as an
[RML-Core](https://w3id.org/rml/core/spec) mapping. Every GraphAr reader opens the result as a
property graph, and every RML-Core processor reads it back as the RDF graph it was written from.

This is the resource of *Leveraging Parquet for Representing RDF Data* (ESWC 2027, Resource track).
It contains Rust crates for GraphAr's information and data files, the RDF writer, and a TypeScript
package that reads a graph through any DuckDB and writes one from typed tables in it. Every crate builds for `wasm32-unknown-unknown`, so
the whole pipeline runs in a browser.

## The format

A written graph is three kinds of file, all of them standard. Nothing else is needed to read it.

```
graph.graph.yml        GraphAr graph document; extra_info names the two files below
Person.vertex.yml …    GraphAr information files, one per vertex and edge type
vertex/  edge/         GraphAr data files: Parquet chunks, adjacency lists, count files
mapping.ttl            RML-Core: how each table and column becomes triples
shapes.ttl             the shape document, exactly as given (or shapes.shex, shapes.shexj)
```

| RDF, typed by shapes | GraphAr |
| --- | --- |
| a shape | a vertex type |
| a node of that shape | a row, its IRI the primary key (`subject`) |
| a predicate with a literal value | a column |
| a predicate pointing at a node of another shape | an edge type `<Shape>_<predicate>_<Shape>` |
| several values | `cardinality: set` |
| a language-tagged string | a `string` column per language the shape lists (`sh:languageIn ("en" "es")`, ShEx `[@en @es]`): `label_en`, `label_es`, the tag in the mapping (`rml:language`) |
| `xsd:gYear`, `xsd:decimal`, … | a `string` column of the lexical form, the datatype in the mapping |

Every column is of a type the specification lists, so GraphAr's C++ library opens the graph whole.

The writer accepts a graph that conforms to the closed reading of its shapes: every subject belongs
to exactly one shape, and every triple fits that shape's properties, cardinalities included. A
subject's shape is its producer's typing, not its `rdf:type`. Any other graph is refused with the
offending subject or triple, and nothing is committed. The information files are written last.

The RDF reading is one plan in the mapping algebra of Min Oo and Hartig (ESWC 2025), and
`mapping.ttl` is that plan serialized as RML-Core. Each triples map is named after the GraphAr
names it reads (`<#Person>`, `<#Person/nick_en>`, `<#Person_knows_Person>`) and declares
`dct:conformsTo` its shape. Reading back gives the triples that were written, up to the canonical
lexical form of literals (`"031"^^xsd:integer` reads as `"31"`).

## Packages

| | what it is |
| --- | --- |
| [`graphar-info`](crates/graphar-info) | GraphAr's information files (`GraphInfo`, `VertexInfo`, `EdgeInfo`): load, validate, dump YAML. No IO |
| [`graphar-parquet`](crates/graphar-parquet) | GraphAr's data files in Parquet, written and read through any [`object_store`](https://docs.rs/object_store). Each chunk is one row group whose `Statistics` carry its distinct count |
| [`graphar-rdf`](crates/graphar-rdf) | The writer: RDF plus shapes (read by [rudof](https://github.com/rudof-project/rudof)) as GraphAr plus `mapping.ttl` (written by [`rml`](https://github.com/Kanzo-Tech/rml)). It streams, holding O(subjects + types × chunk size) when edges point at subjects already written |
| [`@kanzo-tech/graphar`](packages/graphar) (npm) | The reader and the writer, both on the host's DuckDB: the writer `COPY`s typed tables to Parquet chunks, and loads WASM only for the information files and `mapping.ttl` |

## API

The npm package has three entry points, one job each. After `attach`, every read is SQL that the
host runs on its own engine, on demand: DuckDB reads only the Parquet columns and row groups a query
needs, over HTTP range requests where the files are remote.

```ts
import { attach } from '@kanzo-tech/graphar';
import { rdf } from '@kanzo-tech/graphar/rdf';
import { write } from '@kanzo-tech/graphar/write';

// Read the property graph: a view per vertex and edge type over the Parquet chunks.
const graph = await attach(engine, 'g', (paths) => paths.map((p) => `${url}/${p}`), { entry: 'graph.graph.yml' });
graph.vertexTypes;                       // types, properties, DuckDB types, Parquet statistics
graph.match([{ as: 'p', type: 'Person' }, { edge: 'knows' }, { as: 'q', type: 'Person' }]).sql;

// Read it as RDF: the same views, through mapping.ttl. null when the graph names no mapping.
const view = await rdf(graph);
view.match({ predicate: namedNode('https://example.org/knows') }).sql;   // a triple pattern as SQL

// Write typed tables as GraphAr: a query per vertex type (subject plus a typed column per property,
// a list where it is a set) and per edge type (source, destination). The host's DuckDB COPYs every
// chunk to Parquet; the information files and mapping.ttl come from the shapes, built for wasm32.
await write(engine, put, { shapes, tables });
```

In Rust, `graphar_rdf::write(store, root, &shapes, subjects, &options)` writes to any
`object_store`, and `graphar-parquet` reads and writes the chunks one at a time.

## Conformance

Every claim is checked in CI against an independent implementation.

| claim | checked by |
| --- | --- |
| The output is valid GraphAr | Apache GraphAr's C++ library (pip `graphar`) opens and reads [`conformance/sample`](conformance/sample) ([`read_cpp.py`](conformance/read_cpp.py)). The crates load every information file and Parquet file of [incubator-graphar-testing](https://github.com/apache/incubator-graphar-testing) |
| `mapping.ttl` is valid RML-Core and reads back the graph | Morph-KGC 2.10 on DuckDB and PostgreSQL, and RMLMapper 8.1 on PostgreSQL, compared by RDF graph isomorphism ([`conformance/rml/run.py`](conformance/rml/run.py)) |
| `mapping.ttl` is the plan | AlgeMapLoom translates it into the same plan, a pipeline per triples map ([`algemaploom.py`](conformance/rml/algemaploom.py)) |
| Every reader gives the same triples | Each graph in [`conformance/rdf`](conformance/rdf) (one per shape syntax: SHACL, ShExC, ShExJ) has an `expected.nt` beside it. The **oracle**, a test fixture in `crates/graphar-rdf/tests/oracle`, evaluates the plan directly over the tables, with no SQL and no Turtle, and writes that file. `@kanzo-tech/graphar/rdf`, Morph-KGC and RMLMapper are compared against it |
| Write then read is the identity | `crates/graphar-rdf/tests/round_trip.rs`, in any order of subjects; SHACL, ShExC and ShExJ give one schema |

The conformance graphs are regenerated by the writer in CI, and CI fails on any difference. Known
defects of the external tools are rewritten or explained in `run.py`, never hidden: for example,
RMLMapper writes PostgreSQL booleans as `t`/`f`.

## Reproducing

Requires Rust (see `rust-toolchain.toml`), Node 22 with pnpm, and Python 3 with Java 21 for the
RML processors.

```sh
cargo test --workspace                                   # crates, round trip, oracle
d=crates/graphar-rdf/tests/data                          # write a graph, and its expected.nt
cargo run -p graphar-rdf --example write -- $d/people.shacl.ttl $d/people.ttl $d/people.labels out 2
pip install duckdb rdflib morph-kgc==2.10.0 duckdb-engine psycopg2-binary
python3 -I conformance/rml/run.py out out/expected.nt    # Morph-KGC on DuckDB (--pg, --rmlmapper for the rest)
pnpm install && pnpm build:wasm && pnpm test             # the npm package on a native DuckDB
pip install graphar==0.13.0.dev1 && python conformance/read_cpp.py conformance   # GraphAr's C++ reader
```

`.github/workflows/ci.yml` runs exactly this, with the versions pinned.

## Where this departs from GraphAr's C++ library

The specification comes first, and the C++ library where the specification is silent. Every
departure is commented in the code with the sentence of the specification it follows. One matters to
a reader: **user-defined types**. The specification allows them ("GraphAr also supports the
user-defined data types", format.md, *Property Data Types*), and C++ parses the declaration
(`gar/v1 (langString)`) but not the type. As a result, `GraphInfo::Load` rejects any graph that uses
one, and the same happens with `time`.

graphar-parquet follows the specification: the caller supplies a user-defined type's Arrow type,
since GraphAr defines none, and [`conformance/user_defined`](conformance/user_defined) is such a
graph. `read_cpp.py` records that C++ refuses it, and that check starts failing the day C++ accepts
it. graphar-rdf declares none, so that C++ opens every graph it writes: a language-tagged string is a
`string` column per language and a year its lexical form, and `read_cpp.py` reads the three
graphs of `conformance/rdf` through C++ to hold it.

## Releasing

The tag decides the version, and every artifact shares it. Bump `version` in every manifest in one
commit, merge it, then publish a GitHub Release tagged `v<version>` on that commit. The release body
is the release notes, and there is no CHANGELOG. `.github/workflows/release.yml` checks the tag
against the manifests, runs CI, and publishes the three crates and the npm package (with
provenance). Zenodo archives each release.

## Citing

Cite the version you used. Every release is archived on [Zenodo](https://zenodo.org) with a DOI;
the concept DOI [10.5281/zenodo.25043912](https://doi.org/10.5281/zenodo.25043912) names every
version. [`CITATION.cff`](CITATION.cff) has the full metadata, and GitHub shows it as *Cite this
repository*.

## License

[Apache License 2.0](LICENSE).
