/**
 * `@kanzo-tech/graphar/rdf`: an attached graph read as RDF, with what its mapping says: how each
 * table and column becomes triples. Labels are not the mapping's but the shapes', and are read from
 * the shape document saved beside the graph.
 *
 * The graph lives in Parquet and is read as GraphAr, by `attach`; this is the reading of the same
 * tables that makes them RDF, for an RDF consumer and for rigour. {@link Rdf.match} is SQL over the
 * graph's views, so a triple pattern is still answered from the Parquet chunks, on demand, and
 * the host runs it, as it runs `Graph.match`'s.
 */

import type { Literal, NamedNode, Quad, Quad_Object, Quad_Subject } from '@rdfjs/types';
import { DataFactory, Parser } from 'n3';

import { ident, lit } from './attach.js';
import { GraphArError } from './error.js';
import type { EdgeType, Graph, Property, Signal, VertexType } from './graph.js';

/** The RML-Core mapping `graphar-rdf` saves beside the information files. */
export const MAPPING_FILE = 'mapping.ttl';
/** The graph document's `extra_info` key naming the RML-Core mapping saved beside the graph. */
export const MAPPING_KEY = 'mapping';
/** The graph document's `extra_info` key naming the shape document saved beside the graph. */
export const SHAPES_KEY = 'shapes';

/** The syntax of each shape document `graphar-rdf` saves, by its file name. */
const SHAPE_FILES = { 'shapes.ttl': 'shacl', 'shapes.shex': 'shexc', 'shapes.shexj': 'shexj' } as const;

/**
 * A graph read as RDF: its types and properties with what the mapping says of them, and its
 * triples. {@link rdf}, for a graph whose document names a mapping.
 */
export interface Rdf {
  /** The graph's vertex types, in its order, each with its class, shape and labels. */
  readonly vertexTypes: readonly RdfVertexType[];
  /** The graph's edge types, in its order, each with its predicate. */
  readonly edgeTypes: readonly RdfEdgeType[];
  /**
   * The triples that match `pattern`, as one SQL query over the graph's views: a row per triple,
   * with the columns {@link TRIPLE_COLUMNS}, every one `VARCHAR`. Only the triples maps that can
   * make such a triple are read, and a bound subject or object is a filter on its column: the
   * mapping read backwards. Without a pattern, every triple. The host runs it, as it runs
   * `Graph.match`'s, and it composes with any other SQL on the engine; to export, its rows are the
   * triples, a literal in its canonical lexical form: the writer stored its value.
   */
  match(pattern?: TriplePattern): { readonly sql: string };
  /** The RML-Core mapping, as it was saved. */
  readonly mapping: string;
  /** The shape document the graph conforms to, as it was saved; absent when none was. */
  readonly shapes?: Shapes;
}

/** A triple pattern: each position bound to a term, or free when absent. */
export interface TriplePattern {
  readonly subject?: NamedNode;
  readonly predicate?: NamedNode;
  readonly object?: NamedNode | Literal;
}

/**
 * The columns of {@link Rdf.match}: the subject's IRI, the predicate's, the object's IRI or
 * lexical form, the object's term type (`IRI`, `BlankNode` or `Literal`), a literal's datatype,
 * and a language-tagged string's tag. A blank node is `_:label`, which no IRI is.
 */
export const TRIPLE_COLUMNS = ['subject', 'predicate', 'object', 'term_type', 'datatype', 'language'] as const;

/** A shape document, as the writer saved it. */
export interface Shapes {
  /** SHACL in Turtle, ShEx in ShExC, or ShEx in ShExJ. */
  readonly syntax: 'shacl' | 'shexc' | 'shexj';
  readonly text: string;
}

/** What the shapes say of a type or a property: absent where they say nothing. */
export interface Labelled {
  /**
   * SHACL's `sh:name`, ShExJ's `rdfs:label` annotation: the one with no language tag, else the
   * `en` one, else the first by language tag.
   */
  readonly label?: string;
  /** SHACL's `sh:description`, ShExJ's `rdfs:comment` annotation, chosen as {@link Labelled.label} is. */
  readonly description?: string;
}

/** A vertex type: the subjects of one shape. */
export interface RdfVertexType extends VertexType, Labelled {
  /** The class the type's shape fixes: every subject has this `rdf:type`. */
  readonly iri?: string;
  /** The IRI of the shape every subject conforms to; absent when no shape typed the graph. */
  readonly shape?: string;
  /**
   * The graph's table, with each `xsd:gYear` column its year as a `BIGINT` (`asYear` says why):
   * the relation a reader queries. {@link Rdf.match} reads the graph's own.
   */
  readonly table: string;
  readonly properties: readonly RdfProperty[];
}

/** An edge type: a predicate from the subjects of one vertex type to those of another. */
export interface RdfEdgeType extends EdgeType, Labelled {
  /** The predicate. */
  readonly iri: string;
}

/** A property: the subject's IRI, or the objects of one predicate. */
export interface RdfProperty extends Property, Labelled {
  /** The predicate; absent for the subject's own column. */
  readonly iri?: string;
  readonly termType: TermType;
  /**
   * A literal's datatype: `rdf:langString` for a language-tagged string, whose tag is
   * {@link language}.
   */
  readonly datatype?: string;
  /** A language-tagged string's tag, the column's (`rml:language`): a column holds one language. */
  readonly language?: string;
}

/** What a term map makes: `rml:IRI`, `rml:BlankNode` or `rml:Literal`. */
export type TermType = 'IRI' | 'BlankNode' | 'Literal';

const RML = 'http://w3id.org/rml/';
const RDF = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#';
const RDF_TYPE = `${RDF}type`;
const RDF_LANG_STRING = `${RDF}langString`;
const XSD_STRING = 'http://www.w3.org/2001/XMLSchema#string';
/** The datatypes graphar-rdf stores as `double` and `float`: a column of numbers, not of text. */
const FLOATING = new Set(['http://www.w3.org/2001/XMLSchema#double', 'http://www.w3.org/2001/XMLSchema#float']);
/** The datatype graphar-rdf stores as `timestamp`: an instant, in UTC milliseconds. */
const XSD_DATE_TIME_STAMP = 'http://www.w3.org/2001/XMLSchema#dateTimeStamp';
/** An `xsd:dateTimeStamp` lexical form: a date-time with its time zone, which it requires. */
const XSD_G_YEAR = 'http://www.w3.org/2001/XMLSchema#gYear';
/**
 * XML Schema 1.1 Part 2 §3.3.11's lexical space of `xsd:gYear`: at least four digits, a `-` before
 * a year before 1 CE, and an optional zone.
 */
const G_YEAR = '-?[0-9]{4,}(Z|[+-][0-9]{2}:[0-9]{2})?';

/**
 * **A year is a number in the vertex type's {@link RdfVertexType.table}, and text in the graph.**
 * GraphAr has no year (format.md, *Property Data Types*), so the writer stores an `xsd:gYear` as
 * the `string` that keeps its lexical form whole — `0999`, `-2100`, `1605Z` — and {@link Rdf.match}
 * reads that text, so a triple goes back out exactly as it came in. A reader that brushes a
 * timeline wants the year as a number, and the mapping says which columns are years: so the table
 * a reading queries holds the year's number as `BIGINT`, here and once, and no reader casts.
 *
 * The number is the year's and nothing else: a zone (`1605Z`) narrows when the year begins, not
 * which year it is, and is dropped from the number while the triple keeps it. A value outside the
 * lexical space is a graph no conforming writer made: reading it fails with the column and the
 * value named, never a `NULL` in its place. Only the rows a query reads are checked: the table is a
 * projection, not a copy. Its cost, measured on DuckDB 2.0 over 20 million rows on four cores: a
 * filter on the year takes 0.48 s against 0.02 s on an `int64` column (the text's Parquet bounds
 * cannot skip a row group for a number), and a query that does not read the year pays nothing.
 *
 * Rejected: storing the year as an `int64` chunk. The number loses `0999`'s padding and `1605Z`'s
 * zone, so the graph read back as RDF would not be the graph written. What would reverse it: GraphAr
 * gaining a year, or a date type with a year grain.
 *
 * Not done for `xsd:decimal`, which the writer also stores as text: no fixed-scale DuckDB `DECIMAL`
 * holds every decimal, and rounding one would change the value, so a decimal column stays the text
 * its graph holds. What would reverse it: a graph whose readers need its decimals as numbers, and a
 * `DataType` for them, which GraphAr does not define.
 */
function asYear(type: string, property: string): string {
  const column = ident(property);
  const refused = lit(`\`${type}\`.\`${property}\` is an xsd:gYear and holds `);
  return `CASE WHEN regexp_full_match(${column}, '${G_YEAR}') THEN CAST(regexp_extract(${column}, '^-?[0-9]+') AS BIGINT) WHEN ${column} IS NOT NULL THEN error(${refused} || ${column} || ', which is no year') END`;
}

const DATE_TIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/;
const DCT_CONFORMS_TO = 'http://purl.org/dc/terms/conformsTo';
const SH = 'http://www.w3.org/ns/shacl#';
const RDFS_LABEL = 'http://www.w3.org/2000/01/rdf-schema#label';
const RDFS_COMMENT = 'http://www.w3.org/2000/01/rdf-schema#comment';
/** What the triples maps' relative names resolve against: a name nothing dereferences. */
const BASE = 'https://graphar.invalid/mapping.ttl';

/** An object map and its predicate: what it reads and the term it makes. */
interface ObjectMap {
  readonly predicate: string;
  /** The column, as the mapping writes it: a plain or a delimited SQL identifier. */
  readonly reference: string;
  readonly termType: TermType;
  readonly datatype?: string;
  /** The language tag of every value, a constant (`rml:language`), in lower case. */
  readonly language?: string;
}

/** A triples map, in the subset `graphar-rdf` writes. */
interface TriplesMap {
  /** The GraphAr names its IRI's fragment holds: `[type]`, `[type, column]` or `[edge]`. */
  readonly name: readonly string[];
  /** The relation, as SQL: a table name or a query. */
  readonly source: { readonly table: string } | { readonly query: string };
  readonly subject: string;
  /** What the subject map makes: an IRI, or a blank node. */
  readonly subjectType: 'IRI' | 'BlankNode';
  readonly classes: readonly string[];
  readonly shape?: string;
  readonly objects: readonly ObjectMap[];
}

type Node = Quad_Subject | Quad_Object;

const unsupported = (what: string) => new GraphArError('unsupported', `${MAPPING_FILE}: ${what}`, { document: MAPPING_FILE });
const invalid = (what: string) => new GraphArError('invalid', `${MAPPING_FILE}: ${what}`, { document: MAPPING_FILE });

/** A plain or delimited SQL identifier, as RML-IO reads a column or a table name. */
const IDENTIFIER = /^(?:[A-Za-z_][A-Za-z0-9_]*|"(?:[^"]|"")+")$/;
/** The name an identifier names: a delimited one undelimited. */
const named = (identifier: string): string =>
  identifier.startsWith('"') ? identifier.slice(1, -1).replace(/""/g, '"') : identifier;

/**
 * The triples maps of `text`. Every triple of the document is a part of one, or it is refused:
 * only the RML-Core subset `graphar-rdf` writes is read, and anything else is `unsupported`.
 */
function triplesMaps(text: string): TriplesMap[] {
  let quads: Quad[];
  try {
    quads = new Parser({ baseIRI: BASE }).parse(text);
  } catch (cause) {
    throw new GraphArError('unparseable', `${MAPPING_FILE}: not Turtle`, { document: MAPPING_FILE, cause });
  }
  const read = new Set<Quad>();
  /** The predicates of `node`, each triple read once; any other predicate is refused. */
  const fields = (node: Node, at: string, allowed: readonly string[]): Map<string, Quad_Object[]> => {
    const out = new Map<string, Quad_Object[]>();
    for (const q of quads.filter((q) => q.subject.equals(node))) {
      const p = q.predicate.value;
      if (!allowed.includes(p)) throw unsupported(`${at}: <${p}> is not a part of the RML-Core graphar-rdf writes`);
      read.add(q);
      out.set(p, [...(out.get(p) ?? []), q.object]);
    }
    return out;
  };
  const optional = (values: Map<string, Quad_Object[]>, p: string, at: string): Quad_Object | undefined => {
    const v = values.get(p) ?? [];
    if (v.length > 1) throw invalid(`${at}: more than one <${p}>`);
    return v[0];
  };
  const one = (values: Map<string, Quad_Object[]>, p: string, at: string): Quad_Object => {
    const v = optional(values, p, at);
    if (v === undefined) throw invalid(`${at}: no <${p}>`);
    return v;
  };
  const literal = (term: Quad_Object, at: string): string => {
    if (term.termType !== 'Literal') throw invalid(`${at}: not a literal`);
    return term.value;
  };
  const iri = (term: Quad_Object, at: string): string => {
    if (term.termType !== 'NamedNode') throw invalid(`${at}: not an IRI`);
    return term.value;
  };
  const reference = (term: Quad_Object, at: string): string => {
    const r = literal(term, at);
    if (!IDENTIFIER.test(r)) throw unsupported(`${at}: the reference \`${r}\` is not a column name`);
    return r;
  };
  const termType = (term: Quad_Object | undefined, at: string): TermType | undefined => {
    if (term === undefined) return undefined;
    const t = iri(term, at);
    if (t === `${RML}IRI`) return 'IRI';
    if (t === `${RML}BlankNode`) return 'BlankNode';
    if (t === `${RML}Literal`) return 'Literal';
    throw unsupported(`${at}: the term type <${t}>`);
  };

  const maps = quads.filter((q) => q.predicate.value === RDF_TYPE && q.object.value === `${RML}TriplesMap`).map((q) => q.subject);
  const out = maps.map((m): TriplesMap => {
    const at = `<${m.value}>`;
    if (m.termType !== 'NamedNode' || !m.value.startsWith(`${BASE}#`)) throw invalid(`${at}: a triples map not named in the document`);
    const name = m.value.slice(BASE.length + 1).split('/').map(decodeURIComponent);
    const map = fields(m, at, [RDF_TYPE, `${RML}logicalSource`, `${RML}subjectMap`, `${RML}predicateObjectMap`, DCT_CONFORMS_TO]);
    if ((map.get(RDF_TYPE) ?? []).some((t) => t.value !== `${RML}TriplesMap`)) throw unsupported(`${at}: a type other than rml:TriplesMap`);

    const source = fields(one(map, `${RML}logicalSource`, at), `${at} logical source`, [RDF_TYPE, `${RML}source`, `${RML}referenceFormulation`, `${RML}iterator`]);
    // `rml` types the logical source; any other type is not one graphar-rdf writes.
    if ((source.get(RDF_TYPE) ?? []).some((t) => t.value !== `${RML}LogicalSource`)) throw unsupported(`${at}: a logical source typed other than rml:LogicalSource`);
    const described = fields(one(source, `${RML}source`, at), `${at} source`, [RDF_TYPE]);
    if ((described.get(RDF_TYPE) ?? []).map((t) => t.value).join() !== `${RML}Source`) throw unsupported(`${at}: a source other than an anonymous rml:Source`);
    const formulation = iri(one(source, `${RML}referenceFormulation`, at), `${at} reference formulation`);
    const iterator = literal(one(source, `${RML}iterator`, at), `${at} iterator`);
    let relation: TriplesMap['source'];
    if (formulation === `${RML}SQL2008Table`) {
      if (!IDENTIFIER.test(iterator)) throw unsupported(`${at}: the table \`${iterator}\` is not a table name`);
      relation = { table: iterator };
    } else if (formulation === `${RML}SQL2008Query`) {
      relation = { query: iterator };
    } else {
      throw unsupported(`${at}: the reference formulation <${formulation}>`);
    }

    const subject = fields(one(map, `${RML}subjectMap`, at), `${at} subject map`, [`${RML}reference`, `${RML}termType`, `${RML}class`]);
    const subjectType = termType(optional(subject, `${RML}termType`, at), `${at} subject map`) ?? 'IRI';
    if (subjectType === 'Literal') throw invalid(`${at}: a literal subject`);
    const objects = (map.get(`${RML}predicateObjectMap`) ?? []).map((pom): ObjectMap => {
      const p = fields(pom, `${at} predicate-object map`, [`${RML}predicate`, `${RML}objectMap`]);
      const predicate = iri(one(p, `${RML}predicate`, at), `${at} predicate`);
      const where = `${at} object map of <${predicate}>`;
      const om = fields(one(p, `${RML}objectMap`, at), where, [`${RML}reference`, `${RML}termType`, `${RML}datatype`, `${RML}language`]);
      const datatype = optional(om, `${RML}datatype`, where);
      const tag = optional(om, `${RML}language`, where);
      // RML-Core: an object map with a reference makes a literal unless its term type says otherwise.
      const type = termType(optional(om, `${RML}termType`, where), where) ?? 'Literal';
      if (type !== 'Literal' && (datatype !== undefined || tag !== undefined)) throw invalid(`${where}: a node with a datatype or a language`);
      if (datatype !== undefined && tag !== undefined) throw invalid(`${where}: a datatype and a language`);
      const language = tag === undefined ? undefined : literal(tag, `${where} language`).toLowerCase();
      return {
        predicate,
        reference: reference(one(om, `${RML}reference`, where), where),
        termType: type,
        ...(datatype === undefined ? {} : { datatype: iri(datatype, `${where} datatype`) }),
        ...(language === undefined ? {} : { language }),
      };
    });
    const shape = optional(map, DCT_CONFORMS_TO, at);
    return {
      name,
      source: relation,
      subject: reference(one(subject, `${RML}reference`, at), `${at} subject map`),
      subjectType,
      classes: (subject.get(`${RML}class`) ?? []).map((c) => iri(c, `${at} class`)),
      ...(shape === undefined ? {} : { shape: iri(shape, `${at} shape`) }),
      objects,
    };
  });
  const left = quads.find((q) => !read.has(q));
  if (left !== undefined) {
    throw unsupported(`<${left.subject.value}> <${left.predicate.value}>: a triple outside the triples maps graphar-rdf writes`);
  }
  return out;
}

/** Of literals as given, the untagged one, else the `en` one, else the first by tag. */
function chosen(values: readonly { readonly value: string; readonly language: string }[]): string | undefined {
  const sorted = [...values].sort((a, b) => (a.language < b.language ? -1 : a.language > b.language ? 1 : 0));
  return (sorted.find((v) => v.language === '') ?? sorted.find((v) => v.language === 'en') ?? sorted[0])?.value;
}

const labelled = (label: string | undefined, description: string | undefined): Labelled => ({
  ...(label === undefined ? {} : { label }),
  ...(description === undefined ? {} : { description }),
});

/** What the shapes say: of a shape, and of a property of it, by its predicate. */
interface Labels {
  shape(shape: string): Labelled;
  property(shape: string, predicate: string): Labelled;
}

const NONE: Labels = { shape: () => ({}), property: () => ({}) };

/** SHACL: `sh:name` and `sh:description` of the node shape and of its property shapes by `sh:path`. */
function shaclLabels(text: string, document: string): Labels {
  let quads: Quad[];
  try {
    quads = new Parser().parse(text);
  } catch (cause) {
    throw new GraphArError('unparseable', `${document}: not Turtle`, { document, cause });
  }
  const objects = (s: Node, p: string) => quads.filter((q) => q.subject.equals(s) && q.predicate.value === p).map((q) => q.object);
  const words = (s: Node, p: string) =>
    chosen(objects(s, p).flatMap((o) => (o.termType === 'Literal' ? [{ value: o.value, language: o.language }] : [])));
  const of = (s: Node) => labelled(words(s, `${SH}name`), words(s, `${SH}description`));
  const node = (shape: string): NamedNode => DataFactory.namedNode(shape);
  return {
    shape: (shape) => of(node(shape)),
    property: (shape, predicate) => {
      const ps = objects(node(shape), `${SH}property`).find((p) =>
        objects(p, `${SH}path`).some((path) => path.termType === 'NamedNode' && path.value === predicate),
      );
      return ps === undefined ? {} : of(ps);
    },
  };
}

/** ShExJ: the `rdfs:label` and `rdfs:comment` annotations of a shape and of its triple constraints. */
function shexjLabels(text: string, document: string): Labels {
  type Json = Record<string, unknown>;
  let schema: unknown;
  try {
    schema = JSON.parse(text);
  } catch (cause) {
    throw new GraphArError('unparseable', `${document}: not JSON`, { document, cause });
  }
  const isObject = (v: unknown): v is Json => typeof v === 'object' && v !== null && !Array.isArray(v);
  const array = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
  const of = (annotations: unknown): Labelled => {
    const words = (predicate: string) =>
      chosen(
        array(annotations).flatMap((a) => {
          if (!isObject(a) || a['predicate'] !== predicate) return [];
          const o = a['object'];
          if (!isObject(o) || typeof o['value'] !== 'string') return [];
          return [{ value: o['value'], language: typeof o['language'] === 'string' ? o['language'] : '' }];
        }),
      );
    return labelled(words(RDFS_LABEL), words(RDFS_COMMENT));
  };
  const shapes = new Map<string, Json>();
  for (const decl of array(isObject(schema) ? schema['shapes'] : undefined)) {
    if (!isObject(decl) || typeof decl['id'] !== 'string') continue;
    // ShEx 2.1 declares a shape in a `ShapeDecl`; ShEx 2.0 gave the shape expression the id.
    const expr = decl['type'] === 'ShapeDecl' ? decl['shapeExpr'] : decl;
    if (isObject(expr) && expr['type'] === 'Shape') shapes.set(decl['id'], expr);
  }
  const constraints = (e: unknown): Json[] => {
    if (!isObject(e)) return [];
    if (e['type'] === 'TripleConstraint') return [e];
    if (e['type'] === 'EachOf' || e['type'] === 'OneOf') return array(e['expressions']).flatMap(constraints);
    return [];
  };
  return {
    shape: (shape) => of(shapes.get(shape)?.['annotations']),
    property: (shape, predicate) =>
      of(constraints(shapes.get(shape)?.['expression']).find((tc) => tc['predicate'] === predicate && tc['inverse'] !== true)?.['annotations']),
  };
}

/**
 * **The RDF reading of an attached graph** whose document names a mapping under {@link MAPPING_KEY}:
 * each type and property with what the mapping says of it and the labels its shape document gives,
 * and its triple patterns as SQL over the graph's views. `null` for a graph whose document names no
 * mapping.
 *
 * ```ts
 * const graph = await attach(engine, 'job', resolve, { entry: 'graph.graph.yml' });
 * const view = await rdf(graph);
 * const { sql } = view!.match({ predicate: namedNode('https://example.org/knows') });
 * ```
 *
 * The mapping is read beside the graph document, through the engine like every other file, and
 * parsed as Turtle; only the RML-Core subset `graphar-rdf` writes is read. A triples map is named by
 * the GraphAr names it reads — `<#Person>`, `<#Person/nick>`, `<#Person_knows_Person>` — so each is
 * matched to its type, column or edge type by its name, never by reading its SQL.
 *
 * The shape document is the one `extra_info` names under {@link SHAPES_KEY}: `shapes.ttl` (SHACL:
 * `sh:name`, `sh:description`), `shapes.shexj` (ShExJ: `rdfs:label`, `rdfs:comment` annotations) or
 * `shapes.shex` (ShExC, whose annotations are not read: there is no ShExC parser here). Without
 * shapes there are no labels: a consumer shows an IRI's local name.
 *
 * {@link Rdf.match} carries the SQL the mapping holds, so a graph is as trusted as the code it would
 * run: the host's engine decides what a statement may reach.
 *
 * @throws {GraphArError} `unreadable` for a mapping or shape document that does not read;
 *   `unparseable` for one that does not parse; `unsupported` for a mapping outside the subset
 *   `graphar-rdf` writes; `invalid` for one that does not map the graph's types, or an `extra_info`
 *   naming a file `graphar-rdf` does not write.
 */
export async function rdf(graph: Graph, options: Signal = {}): Promise<Rdf | null> {
  const named = (key: string) => graph.extraInfo.find(([k]) => k === key)?.[1];
  const file = named(MAPPING_KEY);
  if (file === undefined) return null;
  if (file !== MAPPING_FILE) {
    throw new GraphArError('invalid', `extra_info \`${MAPPING_KEY}\` names \`${file}\`, not the \`${MAPPING_FILE}\` graphar-rdf writes`);
  }
  const mapping = await graph.text(MAPPING_FILE, options);
  const maps = triplesMaps(mapping);
  let shapes: Shapes | undefined;
  let labels = NONE;
  const shapeFile = named(SHAPES_KEY);
  if (shapeFile !== undefined) {
    const syntax = Object.hasOwn(SHAPE_FILES, shapeFile) ? SHAPE_FILES[shapeFile as keyof typeof SHAPE_FILES] : undefined;
    if (syntax === undefined) {
      throw new GraphArError('invalid', `extra_info \`${SHAPES_KEY}\` names \`${shapeFile}\`, no shape document graphar-rdf writes`);
    }
    const text = await graph.text(shapeFile, options);
    shapes = { syntax, text };
    labels = syntax === 'shacl' ? shaclLabels(text, shapeFile) : syntax === 'shexj' ? shexjLabels(text, shapeFile) : NONE;
  }
  return readingOf(graph, maps, labels, mapping, shapes);
}

/** A literal's datatype as {@link TRIPLE_COLUMNS} gives it: a tagged string's is `rdf:langString`. */
const datatypeOf = (o: ObjectMap): string | undefined =>
  o.termType !== 'Literal' ? undefined : o.language !== undefined ? RDF_LANG_STRING : (o.datatype ?? XSD_STRING);

/** The {@link Rdf} of an attached graph and its triples maps. */
function readingOf(graph: Graph, maps: readonly TriplesMap[], labels: Labels, mapping: string, shapes: Shapes | undefined): Rdf {
  const key = (name: readonly string[]) => name.join('/');
  const byName = new Map(maps.map((m) => [key(m.name), m]));
  for (const m of maps) {
    const [first, column] = m.name;
    const known =
      (m.name.length === 1 && (graph.vertexTypes.some((v) => v.type === first) || graph.edgeTypes.some((e) => e.name === first))) ||
      (m.name.length === 2 && graph.vertexTypes.find((v) => v.type === first)?.properties.some((p) => p.name === column) === true);
    if (!known) throw invalid(`the triples map <#${key(m.name)}> names no type, column or edge type of the graph`);
  }

  const vertexTypes = graph.vertexTypes.map((v): RdfVertexType => {
    const own = byName.get(v.type);
    if (own !== undefined && !('table' in own.source && named(own.source.table) === v.type)) {
      throw invalid(`the triples map <#${v.type}> reads a relation other than \`${v.type}\``);
    }
    if (own !== undefined && own.classes.length > 1) throw unsupported(`<#${v.type}>: more than one class`);
    const shape = own?.shape;
    const reading = maps.filter((m) => m.name[0] === v.type && (m.name.length === 2 || m === own));
    const subjects = new Set(reading.map((m) => named(m.subject)));
    const subjectType = reading[0]?.subjectType ?? 'IRI';
    const properties = v.properties.map((p): RdfProperty => {
      const column = byName.get(key([v.type, p.name]));
      if (column !== undefined && column.objects.length !== 1) throw unsupported(`<#${v.type}/${p.name}>: more than one predicate-object map`);
      const object = column === undefined ? own?.objects.find((o) => named(o.reference) === p.name) : column.objects[0];
      if (object === undefined) {
        if (subjects.has(p.name)) return { ...p, termType: subjectType };
        throw invalid(`no triples map reads \`${v.type}\`.\`${p.name}\``);
      }
      const datatype = datatypeOf(object);
      return {
        ...p,
        iri: object.predicate,
        termType: object.termType,
        ...(datatype === undefined ? {} : { datatype }),
        ...(object.language === undefined ? {} : { language: object.language }),
        ...(shape === undefined ? {} : labels.property(shape, object.predicate)),
      };
    });
    const iri = own?.classes[0];
    const years = properties.filter((p) => p.datatype === XSD_G_YEAR && p.dataType === 'string' && !p.list);
    const table =
      years.length === 0 ? v.table : `(SELECT * REPLACE (${years.map((p) => `${asYear(v.type, p.name)} AS ${ident(p.name)}`).join(', ')}) FROM ${v.table})`;
    // A year's counts are the text's: its nulls are the number's, and its bounds and distinct count
    // are not (`10000` sorts before `2000`; `1605` and `1605Z` are one year).
    const typed = properties.map((p): RdfProperty => {
      if (!years.includes(p)) return p;
      const { stats, ...rest } = p;
      return { ...rest, dataType: 'int64', type: 'BIGINT', ...(stats?.nulls === undefined ? {} : { stats: { nulls: stats.nulls } }) };
    });
    return {
      ...v,
      table,
      ...(iri === undefined ? {} : { iri }),
      ...(shape === undefined ? {} : { shape, ...labels.shape(shape) }),
      properties: typed,
    };
  });
  const edgeTypes = graph.edgeTypes.map((e): RdfEdgeType => {
    const m = byName.get(e.name);
    const object = m?.objects.length === 1 ? m.objects[0] : undefined;
    if (object === undefined) throw invalid(`no triples map with one predicate reads the edge type \`${e.name}\``);
    const shape = vertexTypes.find((v) => v.type === e.srcType)?.shape;
    return { ...e, iri: object.predicate, ...(shape === undefined ? {} : labels.property(shape, object.predicate)) };
  });

  // The mapping's logical tables are the graph's relations by name (`rml:source` is an anonymous
  // `rml:Source`: the host binds the tables). The query binds them to the catalog's views as its
  // own common table expressions, which a table name in it resolves to before any table: nothing
  // is set on the engine, and the mapping's SQL is run as it is written.
  const relations = [...graph.vertexTypes.map((v) => [v.type, v.table] as const), ...graph.edgeTypes.map((e) => [e.name, e.table] as const)];
  const bound = relations.length === 0 ? '' : `WITH ${relations.map(([name, table]) => `${ident(name)} AS (SELECT * FROM ${table})`).join(', ')} `;
  const text = (sql: string) => `CAST(${sql} AS VARCHAR)`;
  const row = (subject: string, predicate: string, object: string, termType: string, datatype: string, language: string) =>
    `SELECT ${[subject, predicate, object, termType, datatype, language].map((c, i) => `${c} AS ${TRIPLE_COLUMNS[i]}`).join(', ')}`;
  const NULL = 'CAST(NULL AS VARCHAR)';

  function match(pattern: TriplePattern = {}): { readonly sql: string } {
    const { subject, predicate, object } = pattern;
    const selects: string[] = [];
    for (const m of maps) {
      const from = 'table' in m.source ? m.source.table : `(${m.source.query})`;
      // A blank node reads as `_:label`: the column holds its label, and no IRI begins `_:`.
      const node = (sql: string, type: TermType) => (type === 'BlankNode' ? `'_:' || ${text(sql)}` : text(sql));
      const s = node(`q.${m.subject}`, m.subjectType);
      const where = [`q.${m.subject} IS NOT NULL`, ...(subject === undefined ? [] : [`${s} = ${lit(subject.value)}`])];
      // A class is a constant object: the pattern decides at once whether the map makes it.
      if (predicate === undefined || predicate.value === RDF_TYPE) {
        for (const c of m.classes) {
          if (object !== undefined && !(object.termType === 'NamedNode' && object.value === c)) continue;
          selects.push(`${row(s, lit(RDF_TYPE), lit(c), lit('IRI'), NULL, NULL)} FROM ${from} AS q WHERE ${where.join(' AND ')}`);
        }
      }
      for (const o of m.objects) {
        if (predicate !== undefined && predicate.value !== o.predicate) continue;
        const datatype = datatypeOf(o);
        const floating = datatype !== undefined && FLOATING.has(datatype);
        // A double or float column is numbers: its text is the engine's (`1.8`, not the canonical
        // `1.8E0`; RDF 1.1 Concepts §3.3 makes them one literal), save the three values XML Schema
        // spells its own way, which DuckDB writes `inf`, `-inf` and `nan`.
        const column = `q.${o.reference}`;
        // An `xsd:dateTimeStamp` column is instants in UTC milliseconds: its text is XML Schema's canonical form,
        // `2021-06-15T08:00:00.25Z`, which no engine cast writes.
        const instant = datatype === XSD_DATE_TIME_STAMP;
        const fraction = `millisecond(${column}) % 1000`;
        const value = floating
          ? `CASE WHEN isnan(${column}) THEN 'NaN' WHEN isinf(${column}) THEN CASE WHEN ${column} > 0 THEN 'INF' ELSE '-INF' END ELSE ${text(column)} END`
          : instant
            ? `strftime(${column}, '%Y-%m-%dT%H:%M:%S') || CASE WHEN ${fraction} = 0 THEN '' ELSE rtrim('.' || lpad(CAST(${fraction} AS VARCHAR), 3, '0'), '0') END || 'Z'`
            : node(column, o.termType);
        const tag = o.language === undefined ? NULL : lit(o.language);
        const filters = [...where, `q.${o.reference} IS NOT NULL`];
        if (object !== undefined) {
          if (object.termType === 'NamedNode') {
            if (o.termType !== 'IRI') continue;
          } else {
            if (o.termType !== 'Literal' || object.datatype.value !== datatype) continue;
            if (o.language !== undefined && object.language.toLowerCase() !== o.language) continue;
          }
          // A number or an instant is matched by its value, which every lexical form of it spells.
          filters.push(
            floating
              ? `${column} = TRY_CAST(${lit(object.value)} AS DOUBLE)`
              : instant
                ? DATE_TIME.test(object.value) ? `epoch_ms(${column}) = ${Date.parse(object.value)}` : 'false'
                : `${value} = ${lit(object.value)}`,
          );
        }
        selects.push(
          `${row(s, lit(o.predicate), value, lit(o.termType), datatype === undefined ? NULL : lit(datatype), tag)} FROM ${from} AS q WHERE ${filters.join(' AND ')}`,
        );
      }
    }
    const body = selects.length === 0 ? `${row(NULL, NULL, NULL, NULL, NULL, NULL)} WHERE false` : selects.join(' UNION ALL ');
    return { sql: `${bound}${body}` };
  }

  return { vertexTypes, edgeTypes, match, mapping, ...(shapes === undefined ? {} : { shapes }) };
}
