//! Triples and a schema to a GraphAr graph.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::Arc;

use arrow_array::builder::ArrayBuilder;
use arrow_array::builder::{
    BooleanBuilder, Date32Builder, Float32Builder, Float64Builder, Int32Builder, Int64Builder,
    ListBuilder, StringBuilder, StructBuilder, TimestampMillisecondBuilder,
};
use arrow_array::{ArrayRef, Int64Array, RecordBatch};
use arrow_schema::{DataType as Arrow, Field, TimeUnit};
use futures_util::{Stream, StreamExt};
use graphar_info::{AdjListType, GraphInfo};
use graphar_parquet::{
    DST_INDEX_COL, Options as Writer, SRC_INDEX_COL, write_edge_vertex_count, write_edges,
    write_vertex_count, write_vertices,
};
use object_store::{ObjectStore, ObjectStoreExt, PutPayload, path::Path};
use oxrdf::{NamedOrBlankNode, Term, Triple};
use parquet::basic::Encoding;
use parquet::file::properties::WriterProperties;
use parquet::schema::types::ColumnPath;

use crate::schema::{Cardinality, Column, Error, Object, Schema, Storage, user_types};
use crate::shapes::Shapes;
use crate::term::{Value, node, parse};
use crate::{
    MAPPING_BASE, MAPPING_FILE, MAPPING_KEY, RDF_LANG_STRING, RDF_TYPE, SHAPES_KEY, SUBJECT, plan,
    rml,
};

/// How [`write()`] writes.
#[derive(Clone, Debug)]
pub struct Options {
    /// The graph's name: `<name>.graph.yml`.
    pub name: String,
    /// The rows of each chunk.
    pub chunk_size: u64,
    /// Parquet's writer settings: the codec.
    pub props: WriterProperties,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            name: "graph".to_owned(),
            chunk_size: 1 << 20,
            props: WriterProperties::default(),
        }
    }
}

/// What [`write()`] wrote.
#[derive(Clone, Debug)]
pub struct Written {
    /// The information files.
    pub info: GraphInfo,
    /// The rows of each vertex type, in the schema's order.
    pub vertices: Vec<(String, u64)>,
    /// The edges of each edge type, in the schema's order.
    pub edges: Vec<(String, u64)>,
    /// The distinct triples written.
    pub triples: u64,
}

/// A subject's place: its vertex type and row.
type Place = (usize, u64);

/// **One subject, typed**: its triples, every one with the same IRI subject, and the label of the
/// vertex type it is a row of. The item [`write()`] streams. A type is a shape, and the label says
/// which shape the subject validates against: the producer states it and guarantees it by
/// construction (a mapping that made the subject for that shape), and [`write()`] assumes it,
/// validating nothing but what placing checks. Never the subject's `rdf:type`: that is a predicate
/// like any other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    /// The vertex type, by its label in the schema.
    pub label: String,
    /// The subject's triples.
    pub triples: Vec<Triple>,
}

/// **Writes the subjects of `subjects` as the GraphAr graph `shapes` describe**, under `root`:
/// every vertex table, every edge table, `mapping.ttl`, the shape
/// document, and the information files last, so a reader that finds the graph document finds
/// everything it names.
///
/// Each [`Subject`] carries its vertex type, and the writer **streams**: a subject is placed and
/// appended to its type's open chunk, and a chunk is written as soon as it is full. A subject that
/// comes twice is refused ([`Error::Ungrouped`]). A source that fails ends the stream with its
/// error ([`Error::Syntax`]), and the graph is not committed. What it holds is what GraphAr's
/// layout forces and no more:
///
/// - every subject seen, by its IRI, with its type and row: an adjacency list holds the row of an
///   edge's destination, and an edge may name a subject before or after its own triples;
/// - per vertex type, the rows of the open chunk, at most `chunk_size`, with their values;
/// - per edge type, the edges from a chunk of sources until that chunk's part is written: at the
///   chunk's end, or, if one of its edges names a subject not yet seen (a forward reference), when
///   the last such subject arrives. Such an edge holds its triple until then;
/// - one subject's triples.
///
/// So with every edge's destination seen before its source, memory is the subjects' IRIs plus a
/// chunk per type; each forward reference holds the part it is in until it is resolved, and at
/// worst — every part holding one until the end — the edges are held as pairs of rows. An edge
/// whose object never arrives as a subject of the destination's type is refused once the stream
/// ends.
///
/// **Rows are in arrival order.** A subject's row in its type, its internal id, is the order it
/// arrived in among that type's subjects. Within a part the edges are sorted by source and then
/// destination row.
///
/// The graph document's `extra_info` names `mapping.ttl` under [`MAPPING_KEY`]. The shape document
/// is saved exactly as it was read, as [`crate::SHACL_FILE`], [`crate::SHEXC_FILE`] or
/// [`crate::SHEXJ_FILE`] by its syntax, and `extra_info` names it under [`SHAPES_KEY`]: the labels of the types and properties are the
/// shapes', and a reader finds them there.
///
/// **The typing is assumed.** It takes each [`Subject`]'s label as the producer gives it, and
/// nothing is validated here but what placement checks, which is the structure of each shape:
/// only a graph that conforms to the closed reading of the schema is written, and every triple of
/// it has one place:
///
/// - every subject is of the vertex type its [`Subject`] names, an IRI or, when the type's shape
///   has the node kind blank node, a blank node, and it is a row of that type;
/// - every triple of it is the `rdf:type` triple its type's shape fixes (stored nowhere: the
///   mapping writes it), a value of a column of that type (an IRI, a blank node, a tagged string,
///   or a literal of the column's datatype that is a value the column holds), or an edge of an
///   edge type from it, whose object is a row of the destination;
/// - a single-valued column has at most one value per subject;
/// - every subject has what its shape requires: the `rdf:type` triple of the class it fixes, and
///   at least the minimum of each column and edge type ([`crate::Column::min`],
///   [`crate::EdgeType::min`]).
///
/// A literal is stored as its value, and reads back in its canonical lexical form. A [`Subject`]
/// with no triples has no IRI and writes nothing.
///
/// **A refused graph is not committed.** The information files are written last, and only once
/// every triple is placed, so on any refusal there is no graph document, and no reader finds a
/// graph. What had been written by then is left: the full chunks of each vertex type and the parts
/// of the edges from them, without count files, mapping, shape document or information files.
/// Nothing deletes them; a write to the same root overwrites them. Write into an empty root: one
/// that holds a graph keeps its information files, which a refused write leaves naming chunks it
/// has replaced.
///
/// # Errors
/// [`Error::Ungrouped`] for a subject that comes twice; [`Error::Typing`] for a subject whose label
/// is no vertex type of the schema; [`Error::Missing`] for a subject with fewer values of a
/// predicate than its shape requires; [`Error::Unplaced`] for the first triple with no place, a
/// subject of the other node kind, or a triple whose subject is not its [`Subject`]'s; what the
/// schema's own check refuses; what the source, the store or the writers refuse.
pub async fn write(
    store: &dyn ObjectStore,
    root: &Path,
    shapes: &Shapes,
    subjects: impl Stream<Item = Result<Subject, Error>>,
    options: &Options,
) -> Result<Written, Error> {
    let schema = shapes.schema();
    let Layout { info, files } = layout(shapes, &options.name, options.chunk_size)?;

    let mut subjects = pin!(subjects);
    let mut sink = Sink::new(store, root, schema, &info, options);
    while let Some(Subject { label, triples }) = subjects.next().await.transpose()? {
        let Some(first) = triples.first() else {
            continue;
        };
        if let Some(t) = triples.iter().find(|t| t.subject != first.subject) {
            return Err(unplaced(
                t,
                &format!(
                    "its subject is not {}, the subject it came with",
                    first.subject
                ),
            ));
        }
        let subject = node(&first.subject.clone().into()).expect("a subject is a node");
        if sink.places.contains_key(&subject) {
            return Err(Error::Ungrouped(named(&first.subject)));
        }
        let Some(v) = schema.vertices.iter().position(|v| v.label == label) else {
            return Err(Error::Typing {
                subject: named(&first.subject),
                types: vec![label],
            });
        };
        // The shape's node kind: a table holds IRIs or blank nodes, never both.
        if first.subject.is_blank_node() != schema.vertices[v].blank {
            let kind = if schema.vertices[v].blank {
                "blank nodes"
            } else {
                "IRIs"
            };
            return Err(unplaced(
                first,
                &format!(
                    "{} is not a subject of {label}, whose subjects are {kind}",
                    first.subject
                ),
            ));
        }
        sink.subject(subject, v, distinct(triples)).await?;
    }
    let (vertices, edges, count) = sink.finish().await?;

    for (path, text) in files {
        put(store, root, &path, text.into_bytes()).await?;
    }
    Ok(Written {
        info,
        vertices,
        edges,
        triples: count,
    })
}

/// **The files of a graph that are not its data**, in the order they are put, and its information:
/// `mapping.ttl`, the shape document as it was read, and the information files, the graph document
/// last. A writer puts them after every chunk, so a reader that finds the graph document finds
/// everything it names. [`write()`] puts them, and so does a host that writes the tables itself
/// (`@kanzo-tech/graphar/write`, with its engine's `COPY`): the layout is this crate's either way.
#[derive(Clone, Debug)]
pub struct Layout {
    /// The graph's information: its types, their prefixes and chunk sizes.
    pub info: GraphInfo,
    /// Each file, by its path under the graph's root, and its text.
    pub files: Vec<(String, String)>,
}

/// The [`Layout`] of the graph `shapes` describe, named `name`, of chunks of `chunk_size` rows.
///
/// # Errors
/// What the schema's own check refuses, and what the mapping's or the information files' writer
/// refuses.
pub fn layout(shapes: &Shapes, name: &str, chunk_size: u64) -> Result<Layout, Error> {
    let schema = shapes.schema();
    let text = ::rml::rdf::write_turtle(&rml(&plan(schema)?)?, Some(MAPPING_BASE))?;
    let mut info = schema.graph_info(name, chunk_size);
    // The mapping and the shape document, named in the graph document: GraphAr's own extension
    // point, so a reader finds them without guessing at file names.
    let file = shapes.syntax().file();
    info.extra_info.extend([
        (MAPPING_KEY.to_owned(), MAPPING_FILE.to_owned()),
        (SHAPES_KEY.to_owned(), file.to_owned()),
    ]);
    let mut files = vec![
        (MAPPING_FILE.to_owned(), text),
        (file.to_owned(), shapes.text().to_owned()),
    ];
    files.extend(info.dump()?);
    Ok(Layout { info, files })
}

/// A subject's triples once each, in the order of their N-Triples: the order a refusal names the
/// first of.
fn distinct(mut triples: Vec<Triple>) -> Vec<Triple> {
    triples.sort_by_cached_key(ToString::to_string);
    triples.dedup();
    triples
}

/// The edges of one edge type from one chunk of sources: one part of its adjacency list.
#[derive(Default)]
struct Part {
    /// The end of the sources' chunk, once it is written; `None` while it is open.
    end: Option<u64>,
    /// Each edge's source and destination rows.
    pairs: Vec<(u64, u64)>,
    /// How many edges from the chunk wait for a destination that may make them of this type.
    ahead: usize,
}

/// A forward reference: an edge from row `row`, in chunk `part`, whose destination had not
/// arrived, the `arrival`-th such edge. It is of one of `candidates`, the edge types of its
/// predicate from its source's type, one per destination type: the type its destination arrives
/// as says which, and until then every candidate's part waits for it.
struct Waiting {
    arrival: u64,
    triple: Triple,
    candidates: Vec<usize>,
    part: u64,
    row: u64,
    /// The source's check of its edge types' minimums, in [`Sink::checks`], when this edge is
    /// one it waits for: an edge of several candidates counts only once its type is known.
    check: Option<u64>,
}

/// A subject's check of its edge types' minimums, held until its last edge of several
/// candidates has a destination.
struct Check {
    subject: String,
    v: usize,
    out: Vec<u32>,
    waiting: usize,
}

/// A vertex type's open chunk.
struct Open {
    /// The type's rows so far, the open chunk's among them.
    count: u64,
    /// The open chunk's subjects.
    subjects: Vec<String>,
    /// The open chunk's values, column by column, row by row.
    cells: Vec<Vec<Vec<Value>>>,
}

/// The placement: subjects in, chunks and parts out as soon as they are complete.
struct Sink<'a> {
    store: &'a dyn ObjectStore,
    root: &'a Path,
    schema: &'a Schema,
    info: &'a GraphInfo,
    writer: Writer,
    chunk_size: u64,
    /// Every subject placed, by IRI.
    places: HashMap<String, Place>,
    /// Per vertex type.
    open: Vec<Open>,
    /// Per edge type: its parts not yet written, by index, and the edges written.
    parts: Vec<HashMap<u64, Part>>,
    edges: Vec<u64>,
    /// Per edge type, the index of its source and destination types.
    source: Vec<usize>,
    destination: Vec<usize>,
    /// The forward references, by the IRI they wait for.
    waiting: HashMap<String, Vec<Waiting>>,
    arrivals: u64,
    /// The checks held for forward references, by number.
    checks: HashMap<u64, Check>,
    next_check: u64,
    triples: u64,
}

impl<'a> Sink<'a> {
    fn new(
        store: &'a dyn ObjectStore,
        root: &'a Path,
        schema: &'a Schema,
        info: &'a GraphInfo,
        options: &Options,
    ) -> Self {
        let index = |label: &str| {
            schema
                .vertices
                .iter()
                .position(|v| v.label == label)
                .expect("checked")
        };
        Self {
            store,
            root,
            schema,
            info,
            writer: Writer {
                props: index_encoding(options.props.clone()),
                user_types: user_types(),
            },
            chunk_size: options.chunk_size,
            places: HashMap::new(),
            open: schema
                .vertices
                .iter()
                .map(|v| Open {
                    count: 0,
                    subjects: Vec::new(),
                    cells: vec![Vec::new(); v.columns.len()],
                })
                .collect(),
            parts: schema.edges.iter().map(|_| HashMap::new()).collect(),
            edges: vec![0; schema.edges.len()],
            source: schema.edges.iter().map(|e| index(&e.source)).collect(),
            destination: schema.edges.iter().map(|e| index(&e.destination)).collect(),
            waiting: HashMap::new(),
            arrivals: 0,
            checks: HashMap::new(),
            next_check: 0,
            triples: 0,
        }
    }

    /// Places `subject`, a row of type `v`, with its triples (once each), and writes its type's
    /// chunk if that fills it, and any part the subject was the last forward reference of.
    async fn subject(&mut self, subject: String, v: usize, ts: Vec<Triple>) -> Result<(), Error> {
        let schema = self.schema;
        let vertex = &schema.vertices[v];
        let row = self.open[v].count;
        let chunk = row / self.chunk_size;
        self.places.insert(subject.clone(), (v, row));

        // The edges that named it before it arrived: its type says which edge type each is.
        for w in self.waiting.remove(&subject).unwrap_or_default() {
            let Some(&e) = w.candidates.iter().find(|&&e| self.destination[e] == v) else {
                return Err(not_a_row(&w.triple, &self.destinations(&w.candidates)));
            };
            self.parts[e]
                .get_mut(&w.part)
                .expect("a waiting part")
                .pairs
                .push((w.row, row));
            for &c in &w.candidates {
                let part = self.parts[c].get_mut(&w.part).expect("a waiting part");
                part.ahead -= 1;
                if part.ahead == 0 && part.end.is_some() {
                    self.flush(c, w.part).await?;
                }
            }
            if let Some(id) = w.check {
                let check = self.checks.get_mut(&id).expect("a held check");
                check.out[e] += 1;
                check.waiting -= 1;
                if check.waiting == 0 {
                    let check = self.checks.remove(&id).expect("a held check");
                    self.minimums(&check.subject, check.v, &check.out)?;
                }
            }
        }

        let mut cells: Vec<Vec<Value>> = vec![Vec::new(); vertex.columns.len()];
        let mut classed = false;
        let mut out = vec![0u32; schema.edges.len()];
        let mut held = 0;
        for t in &ts {
            let p = t.predicate.as_str();
            if p == RDF_TYPE
                && vertex
                    .class
                    .as_deref()
                    .is_some_and(|c| matches!(&t.object, Term::NamedNode(o) if o.as_str() == c))
            {
                classed = true;
                continue;
            }
            // A column of the predicate that holds the object: at most one does
            // (`Schema::check`).
            let mut columns = vertex
                .columns
                .iter()
                .enumerate()
                .filter(|(_, c)| c.predicate == p)
                .peekable();
            let is_column = columns.peek().is_some();
            if let Some((c, value)) =
                columns.find_map(|(c, column)| value(column, &t.object).map(|value| (c, value)))
            {
                let column = &vertex.columns[c];
                let cell = &mut cells[c];
                if !cell.contains(&value) {
                    if column.cardinality == Cardinality::Single && !cell.is_empty() {
                        return Err(unplaced(
                            t,
                            &format!("{}.{} has at most one value", vertex.label, column.name),
                        ));
                    }
                    cell.push(value);
                }
                continue;
            }
            // Otherwise an edge of an edge type of the predicate from this type: one per
            // destination type, and the object's type says which.
            let candidates: Vec<usize> = (0..schema.edges.len())
                .filter(|&e| self.source[e] == v && schema.edges[e].predicate == p)
                .collect();
            if candidates.is_empty() {
                let reason = if is_column {
                    let names: Vec<String> = vertex
                        .columns
                        .iter()
                        .filter(|c| c.predicate == p)
                        .map(|c| format!("{}.{}", vertex.label, c.name))
                        .collect();
                    format!("not a value of {}", names.join(" or "))
                } else {
                    format!("{} has no column or edge of it", vertex.label)
                };
                return Err(unplaced(t, &reason));
            }
            let Some(o) = node(&t.object) else {
                return Err(not_a_row(t, &self.destinations(&candidates)));
            };
            if let Some(&(d, r)) = self.places.get(&o) {
                let Some(&e) = candidates.iter().find(|&&e| self.destination[e] == d) else {
                    return Err(not_a_row(t, &self.destinations(&candidates)));
                };
                self.parts[e].entry(chunk).or_default().pairs.push((row, r));
                out[e] += 1;
                continue;
            }
            for &c in &candidates {
                self.parts[c].entry(chunk).or_default().ahead += 1;
            }
            let check = if let [e] = candidates[..] {
                out[e] += 1;
                None
            } else {
                held += 1;
                Some(self.next_check)
            };
            self.waiting.entry(o).or_default().push(Waiting {
                arrival: self.arrivals,
                triple: t.clone(),
                candidates,
                part: chunk,
                row,
                check,
            });
            self.arrivals += 1;
        }
        self.required(&subject, v, classed, &cells)?;
        if held == 0 {
            self.minimums(&subject, v, &out)?;
        } else {
            self.checks.insert(
                self.next_check,
                Check {
                    subject: subject.clone(),
                    v,
                    out,
                    waiting: held,
                },
            );
            self.next_check += 1;
        }
        self.triples += ts.len() as u64;

        let open = &mut self.open[v];
        for (c, mut cell) in cells.into_iter().enumerate() {
            cell.sort_by_key(crate::term::lexical_of);
            open.cells[c].push(cell);
        }
        open.subjects.push(subject);
        open.count += 1;
        if open.count.is_multiple_of(self.chunk_size) {
            self.close(v).await?;
        }
        Ok(())
    }

    /// Refuses `subject`, a row of type `v`, if it has fewer values than its shape requires: the
    /// class the shape fixes, or the minimum of a column (its `cells`).
    fn required(
        &self,
        subject: &str,
        v: usize,
        classed: bool,
        cells: &[Vec<Value>],
    ) -> Result<(), Error> {
        let vertex = &self.schema.vertices[v];
        let missing = |predicate: &str, reason: String| Error::Missing {
            subject: subject.to_owned(),
            predicate: predicate.to_owned(),
            reason,
        };
        if let Some(class) = &vertex.class
            && !classed
        {
            return Err(missing(
                RDF_TYPE,
                format!(
                    "{} fixes the class <{class}>, and it has no such rdf:type",
                    vertex.label
                ),
            ));
        }
        for (column, cell) in vertex.columns.iter().zip(cells) {
            if cell.len() < column.min as usize {
                return Err(missing(
                    &column.predicate,
                    fewer(
                        format!("{}.{}", vertex.label, column.name),
                        cell.len(),
                        column.min,
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Refuses `subject`, a row of type `v`, if it has fewer edges of an edge type from it than
    /// its shape requires (`out`, its edges of each).
    fn minimums(&self, subject: &str, v: usize, out: &[u32]) -> Result<(), Error> {
        for (e, edge) in self.schema.edges.iter().enumerate() {
            if self.source[e] == v && out[e] < edge.min {
                return Err(Error::Missing {
                    subject: subject.to_owned(),
                    predicate: edge.predicate.clone(),
                    reason: fewer(edge.triple(), out[e] as usize, edge.min),
                });
            }
        }
        Ok(())
    }

    /// The destination types of the edge types `edges`, as an error names them.
    fn destinations(&self, edges: &[usize]) -> String {
        let names: Vec<&str> = edges
            .iter()
            .map(|&e| self.schema.edges[e].destination.as_str())
            .collect();
        names.join(" or ")
    }

    /// Writes the open chunk of type `v`, and the part of every edge type from it whose
    /// destinations are all known.
    async fn close(&mut self, v: usize) -> Result<(), Error> {
        let schema = self.schema;
        let vertex = &schema.vertices[v];
        let open = &mut self.open[v];
        let chunk = (open.count - 1) / self.chunk_size;
        let mut columns: Vec<(String, ArrayRef)> =
            vec![(SUBJECT.to_owned(), strings(&open.subjects))];
        for (column, cells) in vertex.columns.iter().zip(&open.cells) {
            columns.push((column.name.clone(), array(column, cells)?));
        }
        let batch = RecordBatch::try_from_iter(columns)?;
        write_vertices(
            self.store,
            self.root,
            &self.info.vertices[v],
            chunk,
            &[batch],
            &self.writer,
        )
        .await?;
        open.subjects.clear();
        open.cells.iter_mut().for_each(Vec::clear);
        let end = open.count;
        for e in 0..schema.edges.len() {
            if self.source[e] != v {
                continue;
            }
            let part = self.parts[e].entry(chunk).or_default();
            part.end = Some(end);
            if part.ahead == 0 {
                self.flush(e, chunk).await?;
            }
        }
        Ok(())
    }

    /// Writes part `p` of edge type `e`, whose sources' chunk is written and whose destinations
    /// are all known.
    async fn flush(&mut self, e: usize, p: u64) -> Result<(), Error> {
        let part = self.parts[e].remove(&p).expect("a part");
        let mut pairs: Vec<(i64, i64)> = part
            .pairs
            .into_iter()
            .map(|(src, dst)| (src as i64, dst as i64))
            .collect();
        pairs.sort_unstable();
        let src: ArrayRef = Arc::new(Int64Array::from_iter_values(pairs.iter().map(|p| p.0)));
        let dst: ArrayRef = Arc::new(Int64Array::from_iter_values(pairs.iter().map(|p| p.1)));
        let batch = RecordBatch::try_from_iter([(SRC_INDEX_COL, src), (DST_INDEX_COL, dst)])?;
        let end = part.end.expect("a written chunk");
        self.edges[e] += write_edges(
            self.store,
            self.root,
            &self.info.edges[e],
            AdjListType::OrderedBySource,
            p * self.chunk_size..end,
            &[batch],
            &self.writer,
        )
        .await?;
        Ok(())
    }

    /// Refuses an edge to a subject that never arrived, then writes every open chunk, the parts
    /// from them, and the count files: the rows of each vertex type, the edges of each edge type,
    /// and the triples.
    #[allow(clippy::type_complexity)]
    async fn finish(mut self) -> Result<(Vec<(String, u64)>, Vec<(String, u64)>, u64), Error> {
        let schema = self.schema;
        if let Some(w) = self.waiting.values().flatten().min_by_key(|w| w.arrival) {
            return Err(not_a_row(&w.triple, &self.destinations(&w.candidates)));
        }
        for v in 0..schema.vertices.len() {
            if !self.open[v].count.is_multiple_of(self.chunk_size) {
                self.close(v).await?;
            }
        }
        debug_assert!(self.parts.iter().all(HashMap::is_empty));
        let mut vertices = Vec::new();
        for (v, vertex) in schema.vertices.iter().enumerate() {
            let n = self.open[v].count;
            write_vertex_count(self.store, self.root, &self.info.vertices[v], n).await?;
            vertices.push((vertex.label.clone(), n));
        }
        let mut edges = Vec::new();
        for (e, edge) in schema.edges.iter().enumerate() {
            write_edge_vertex_count(
                self.store,
                self.root,
                &self.info.edges[e],
                AdjListType::OrderedBySource,
                self.open[self.source[e]].count,
            )
            .await?;
            edges.push((edge.triple(), self.edges[e]));
        }
        Ok((vertices, edges, self.triples))
    }
}

fn fewer(what: String, has: usize, min: u32) -> String {
    format!("{what} has {has} values, and its shape requires at least {min}")
}

fn not_a_row(t: &Triple, destination: &str) -> Error {
    unplaced(t, &format!("its object is not a row of {destination}"))
}

/// `props`, with GraphAr's internal-id columns delta-encoded and out of the dictionary: a vertex
/// chunk's ids are consecutive, an adjacency list's sources sorted, so their deltas are small, and a
/// dictionary of distinct ids is as large as the ids. A caller's own setting for these columns is
/// replaced; every other setting is the caller's.
fn index_encoding(props: WriterProperties) -> WriterProperties {
    let mut builder = props.into_builder();
    for column in [
        graphar_parquet::VERTEX_INDEX_COL,
        SRC_INDEX_COL,
        DST_INDEX_COL,
    ] {
        let path = ColumnPath::from(column);
        builder = builder
            .set_column_dictionary_enabled(path.clone(), false)
            .set_column_encoding(path, Encoding::DELTA_BINARY_PACKED);
    }
    builder.build()
}

async fn put(
    store: &dyn ObjectStore,
    root: &Path,
    relative: &str,
    bytes: Vec<u8>,
) -> Result<(), Error> {
    let path: Path = root
        .parts()
        .chain(
            Path::parse(relative)
                .map_err(|e| Error::Invalid(e.to_string()))?
                .parts(),
        )
        .collect();
    store.put(&path, PutPayload::from(bytes)).await?;
    Ok(())
}

/// The value an object is in `column`, if it is one the column holds and gives back.
fn value(column: &Column, object: &Term) -> Option<Value> {
    match (&column.object, object) {
        (Object::Iri, Term::NamedNode(n)) => Some(Value::Text(n.as_str().to_owned())),
        (Object::BlankNode, Term::BlankNode(b)) => Some(Value::Text(b.as_str().to_owned())),
        (Object::Literal(dt), Term::Literal(l))
            if l.language().is_none() && l.datatype().as_str() == dt =>
        {
            parse(column.storage(), l.value())
        }
        (Object::LangString, Term::Literal(l)) => l
            .language()
            .map(|tag| Value::Text(format!("{tag}@{}", l.value()))),
        (Object::Literal(dt), Term::Literal(l)) if dt == RDF_LANG_STRING => l
            .language()
            .map(|tag| Value::Text(format!("{tag}@{}", l.value()))),
        _ => None,
    }
}

/// A subject as an error names it: its IRI, or `_:label`.
fn named(subject: &NamedOrBlankNode) -> String {
    match subject {
        NamedOrBlankNode::NamedNode(n) => n.as_str().to_owned(),
        NamedOrBlankNode::BlankNode(b) => b.to_string(),
    }
}

fn unplaced(t: &Triple, reason: &str) -> Error {
    Error::Unplaced {
        triple: format!("{t} ."),
        reason: reason.to_owned(),
    }
}

fn strings(values: &[String]) -> ArrayRef {
    Arc::new(arrow_array::StringArray::from_iter_values(values))
}

/// A column of `cells`, one entry per row: no value is a null, and a set is a list.
fn array(column: &Column, cells: &[Vec<Value>]) -> Result<ArrayRef, Error> {
    let storage = column.storage();
    if column.cardinality == Cardinality::Single {
        let mut b = builder(storage);
        for cell in cells {
            b.append(cell.first());
        }
        return Ok(b.finish());
    }
    let mut lists = ListBuilder::new(builder(storage)).with_field(Arc::new(Field::new(
        "item",
        arrow_type(storage),
        false,
    )));
    for cell in cells {
        for v in cell {
            lists.values().append(Some(v));
        }
        lists.append(true);
    }
    Ok(Arc::new(lists.finish()))
}

fn arrow_type(storage: Storage) -> Arrow {
    match storage {
        Storage::String => Arrow::Utf8,
        Storage::Int64 => Arrow::Int64,
        Storage::Int32 | Storage::Year => Arrow::Int32,
        Storage::Bool => Arrow::Boolean,
        Storage::Date => Arrow::Date32,
        // Without a zone, as C++ writes a `timestamp`: the instant is UTC's, the column's milliseconds.
        Storage::Timestamp => Arrow::Timestamp(TimeUnit::Millisecond, None),
        Storage::Double => Arrow::Float64,
        Storage::Float => Arrow::Float32,
        Storage::LangString => crate::schema::lang_string_type(),
    }
}

/// An Arrow builder of one storage.
enum Builder {
    String(StringBuilder),
    Int64(Int64Builder),
    Int32(Int32Builder),
    Bool(BooleanBuilder),
    Date(Date32Builder),
    Timestamp(TimestampMillisecondBuilder),
    Double(Float64Builder),
    Float(Float32Builder),
    Lang(StructBuilder),
}

fn builder(storage: Storage) -> Builder {
    match storage {
        Storage::String => Builder::String(StringBuilder::new()),
        Storage::Int64 => Builder::Int64(Int64Builder::new()),
        Storage::Int32 | Storage::Year => Builder::Int32(Int32Builder::new()),
        Storage::Bool => Builder::Bool(BooleanBuilder::new()),
        Storage::Date => Builder::Date(Date32Builder::new()),
        Storage::Timestamp => Builder::Timestamp(TimestampMillisecondBuilder::new()),
        Storage::Double => Builder::Double(Float64Builder::new()),
        Storage::Float => Builder::Float(Float32Builder::new()),
        Storage::LangString => {
            let Arrow::Struct(fields) = crate::schema::lang_string_type() else {
                unreachable!("a struct")
            };
            Builder::Lang(StructBuilder::from_fields(fields, 0))
        }
    }
}

impl ArrayBuilder for Builder {
    fn len(&self) -> usize {
        self.inner().len()
    }
    fn finish(&mut self) -> ArrayRef {
        self.inner_mut().finish()
    }
    fn finish_cloned(&self) -> ArrayRef {
        self.inner().finish_cloned()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn into_box_any(self: Box<Self>) -> Box<dyn std::any::Any> {
        self
    }
}

impl Builder {
    fn inner(&self) -> &dyn arrow_array::builder::ArrayBuilder {
        match self {
            Self::String(b) => b,
            Self::Int64(b) => b,
            Self::Int32(b) => b,
            Self::Bool(b) => b,
            Self::Date(b) => b,
            Self::Timestamp(b) => b,
            Self::Double(b) => b,
            Self::Float(b) => b,
            Self::Lang(b) => b,
        }
    }
    fn inner_mut(&mut self) -> &mut dyn arrow_array::builder::ArrayBuilder {
        match self {
            Self::String(b) => b,
            Self::Int64(b) => b,
            Self::Int32(b) => b,
            Self::Bool(b) => b,
            Self::Date(b) => b,
            Self::Timestamp(b) => b,
            Self::Double(b) => b,
            Self::Float(b) => b,
            Self::Lang(b) => b,
        }
    }

    fn append(&mut self, value: Option<&Value>) {
        match (self, value) {
            (Self::String(b), Some(Value::Text(t))) => b.append_value(t),
            (Self::String(b), _) => b.append_null(),
            (Self::Int64(b), Some(Value::Int64(i))) => b.append_value(*i),
            (Self::Int64(b), _) => b.append_null(),
            (Self::Int32(b), Some(Value::Int32(i) | Value::Year(i))) => b.append_value(*i),
            (Self::Int32(b), _) => b.append_null(),
            (Self::Bool(b), Some(Value::Bool(v))) => b.append_value(*v),
            (Self::Bool(b), _) => b.append_null(),
            (Self::Date(b), Some(Value::Date(d))) => b.append_value(*d),
            (Self::Date(b), _) => b.append_null(),
            (Self::Timestamp(b), Some(Value::Timestamp(t))) => b.append_value(*t),
            (Self::Timestamp(b), _) => b.append_null(),
            (Self::Double(b), Some(Value::Double(v))) => b.append_value(*v),
            (Self::Double(b), _) => b.append_null(),
            (Self::Float(b), Some(Value::Float(v))) => b.append_value(*v),
            (Self::Float(b), _) => b.append_null(),
            (Self::Lang(b), value) => {
                // A tagged value is held as `tag@form` until here: the tag has no `@`.
                let (tag, form) = match value {
                    Some(Value::Text(t)) => t.split_once('@').map_or(("", ""), |(t, f)| (t, f)),
                    _ => ("", ""),
                };
                b.field_builder::<StringBuilder>(0)
                    .expect("value")
                    .append_value(form);
                b.field_builder::<StringBuilder>(1)
                    .expect("lang")
                    .append_value(tag);
                b.append(value.is_some());
            }
        }
    }
}
