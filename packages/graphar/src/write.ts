/**
 * `@kanzo-tech/graphar/write`: typed tables written as an Apache GraphAr graph, inside the host's
 * DuckDB. The tables are queries — a vertex type's subjects with a typed column a property, an edge
 * type's `(source, destination)` pairs, as `@fossil-lang/wasm`'s `program.compile()` hands a
 * program over — and every chunk is the engine's own `COPY … TO` Parquet: no row crosses into
 * JavaScript. What the graph is made of besides its tables — `mapping.ttl`, the shape document and
 * the information files — is `graphar-rdf`'s `layout`, the one module this entry loads, so the
 * Rust writer and this one lay a graph out alike.
 *
 * The rejected alternative is what preceded it: the producer's triples, a subject at a time, as
 * RDF/JS quads, written out as N-Triples for `graphar-rdf`'s writer to parse and pivot back into the
 * tables the producer's own query had built (keasy, December 2026). What would bring it back is a
 * producer that has triples and no tables; it can still put them through `graphar-rdf`'s `write` in
 * Rust.
 */

// '../pkg/graphar_rdf_wasm.js' is wasm-bindgen's `--target web` glue, which `build:wasm` makes:
// gitignored, and in the published tarball.
import init, { type InitInput, layout as layoutOf } from '../pkg/graphar_rdf_wasm.js';

import { DST_INDEX_COL, SRC_INDEX_COL, VERTEX_INDEX_COL, ident, lit, type Table } from './attach.js';
import { GraphArError } from './error.js';
import {
  type EdgeInfo,
  type VertexInfo,
  adjListChunk,
  edgeCount,
  edgeName,
  edgeVertexCount,
  offsetChunk,
  parseEdge,
  parseVertex,
  vertexChunk,
  vertexCount,
} from './info.js';
import type { Shapes } from './rdf.js';

export type { InitInput };

/**
 * The engine, as the writer needs it: a statement in, an answer in columns out, and the bytes of a
 * file a `COPY … TO` wrote — DuckDB-WASM's `copyFileToBuffer` and `dropFiles`, by their names. A
 * native host reads the file off its disk.
 */
export interface Engine {
  query(sql: string, options: { readonly signal: AbortSignal }): Promise<Table>;
  /** The bytes of a file a statement wrote under `name`. */
  copyFileToBuffer(name: string): Promise<Uint8Array>;
  /** Forget the files. A name the engine does not hold is ignored. */
  dropFiles(names: readonly string[]): Promise<void>;
}

/**
 * Where the graph goes: the host puts `bytes` at `path`, relative to the graph's root, and
 * resolves once it is stored. Called once per file, the graph document last.
 */
export type Put = (path: string, bytes: Uint8Array, options: { readonly signal: AbortSignal }) => Promise<void>;

/** One table, as a query the engine runs. */
export interface TableQuery {
  readonly label: string;
  readonly sql: string;
}

/**
 * **The tables of a graph**, as a producer that typed them hands them over — `@fossil-lang/types`'
 * `Plan` is one, structurally:
 *
 * - `schema.nodes[i]` names `vertices[i]`: its label, and each property's column by `name`, its
 *   predicate by `iri`, and what its values are by `object`: `iri`, `blank`, or a literal's
 *   datatype IRI (`rdf:langString` for a tagged text) — as the layout names a column's. The query answers `subject` — an IRI, or a blank node as `_:` and its label
 *   — and the columns, typed: a multi-valued property a list, a tagged text `STRUCT(value, lang)` (its tag one the shape lists),
 *   an absent value `NULL`. One row a subject.
 * - `schema.edges[i]` names `edges[i]`: the source and destination types and the predicate. The
 *   query answers `(source, destination)`, the two subjects.
 *
 * A type is matched to the shapes' by its label, a column by its predicate and what its values are,
 * an edge type by its source, predicate and destination. A predicate the shapes give one column
 * needs no `object`; one they give several (`ex:year xsd:integer ; ex:year xsd:string`) needs it
 * on each property of it, since only it says which column a property fills: matched by the
 * predicate alone, every column of it would read the same values. The languages of a tagged text
 * are one property, its `STRUCT`s split by tag. A property with no predicate is not RDF, and is not written.
 */
export interface Tables {
  readonly schema: {
    readonly nodes: readonly {
      readonly label: string;
      readonly properties: readonly { readonly name: string; readonly iri?: string; readonly object?: string }[];
    }[];
    readonly edges: readonly { readonly source: string; readonly destination: string; readonly iri?: string }[];
  };
  readonly vertices: readonly TableQuery[];
  readonly edges: readonly TableQuery[];
}

/** A graph to write: its shape document, and its tables. */
export interface Source {
  readonly shapes: Shapes;
  readonly tables: Tables;
}

/** How {@link write} writes. */
export interface WriteOptions {
  /** The graph's name: `<name>.graph.yml`. `graph` by default. */
  readonly name?: string;
  /** The rows of each chunk: 2²⁰ by default. */
  readonly chunkSize?: number;
  /**
   * The subjects of a vertex type its query is asked for at a time: 2¹⁶ by default, and never more
   * than a chunk. A producer pivots its rows there — a list column is a `list()` per subject, which
   * DuckDB cannot spill — so what the write holds grows with this, not with the type: the
   * Statement type of UniProt's human proteome (1.5 M subjects) needs more than 1 GB whole and fits
   * in 512 MB at 2¹⁶, while a smaller batch asks the query more times (December 2026). What would
   * change the default is an engine that spills a list aggregate, which makes the batch a chunk.
   */
  readonly batchSize?: number;
  /**
   * The rows of each Parquet row group: 8192 by default, which DuckDB rounds up to a multiple of its
   * vector of 2048 rows. GraphAr leaves it to the writer; a reader skips a row group its filter
   * excludes, and at 8192 a chunk prunes to a few thousand rows, for 0.5% more bytes on the human
   * proteome than DuckDB's 122 880 (December 2026). What would change the default is a reader that
   * prunes by page, which makes a larger row group free.
   */
  readonly rowGroupSize?: number;
  readonly signal?: AbortSignal;
}

/** What {@link write} wrote. */
export interface Written {
  /** The rows of each vertex type, in the graph's order. */
  readonly vertices: readonly (readonly [string, number])[];
  /** The edges of each edge type, in the graph's order. */
  readonly edges: readonly (readonly [string, number])[];
}

/** The module's file, beside its glue. */
const MODULE = new URL('../pkg/graphar_rdf_wasm_bg.wasm', import.meta.url);

let booted: Promise<unknown> | null = null;

/**
 * Loads the layout's module ahead of the first {@link write}, which loads it itself otherwise. A
 * bundler emits the module as an asset and the browser fetches it; Node, whose `fetch` refuses a
 * `file:` URL, hands the bytes here first. A load that failed is forgotten, so the next tries again.
 */
export function initWriter(wasm?: InitInput): Promise<unknown> {
  if (booted === null) {
    const pending = init({ module_or_path: wasm ?? MODULE });
    booted = pending;
    pending.catch(() => {
      if (booted === pending) booted = null;
    });
  }
  return booted;
}

/** One column of a vertex type, as `graphar-rdf` reads it. */
interface Column {
  readonly name: string;
  readonly predicate: string;
  /** `iri`, `blank`, or a literal's datatype IRI: `rdf:langString` for a tagged text. */
  readonly object: string;
  /** A tagged text's language, the column's one, in lower case. */
  readonly lang?: string | null;
  /** The GraphAr data type that holds it. */
  readonly storage: string;
  readonly set: boolean;
  readonly min: number;
}

/** What `graphar-rdf`'s `layout` answers. */
interface Layout {
  readonly files: readonly (readonly [string, string])[];
  readonly vertices: readonly {
    readonly label: string;
    readonly class?: string | null;
    readonly blank: boolean;
    readonly columns: readonly Column[];
  }[];
  readonly edges: readonly {
    readonly label: string;
    readonly source: string;
    readonly destination: string;
    readonly predicate: string;
    readonly min: number;
  }[];
}

const RDF_TYPE = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#type';
const OFFSET_COL = '_graphArOffset';
/** The column the writer joins edges on: the subject as the producer wrote it. */
const KEY = '_graphar_key';

/** Each write's temporary tables and files, its own, so two writes on one engine never meet. */
let writes = 0;

/** `n` as the eight bytes of a GraphAr count file: one little-endian `int64`. */
function count(n: number): Uint8Array {
  const bytes = new Uint8Array(8);
  new DataView(bytes.buffer).setBigInt64(0, BigInt(n), true);
  return bytes;
}

/** The number an answer holds in its column `n`. */
const one = (answer: Table): number => Number(answer.getChild('n')?.get(0) ?? 0);

/** A message `error()` raises, naming `what`. */
const refuse = (what: string): string => `error(${lit(what)})`;

/** A subject as GraphAr stores it: a blank node by its label, without `_:`. */
const stored = (e: string): string => `CASE WHEN starts_with(${e}, '_:') THEN ${e}[3:] ELSE ${e} END`;

/**
 * `e`, of the engine's type `type`, as the value of one item of a column stored as `storage`.
 *
 * A value GraphAr stores as `string` is a literal's lexical form: XML Schema's canonical decimal (no
 * trailing zero, no point for a whole number), a date-time with its `T`, a blank node's label. An
 * instant is a `timestamp` in milliseconds and no zone, as C++ writes one: the instant UTC's.
 */
function item(e: string, type: string, storage: string, object: string): string {
  switch (storage) {
    case 'string':
      if (object === 'blank') return stored(e);
      if (/^DECIMAL/.test(type)) {
        const text = `CAST(${e} AS VARCHAR)`;
        return `CASE WHEN contains(${text}, '.') THEN regexp_replace(${text}, '\\.?0+$', '') ELSE ${text} END`;
      }
      if (type === 'TIMESTAMP') return `replace(CAST(${e} AS VARCHAR), ' ', 'T')`;
      return `CAST(${e} AS VARCHAR)`;
    case 'int64':
      return `CAST(${e} AS BIGINT)`;
    case 'int32':
      return `CAST(${e} AS INTEGER)`;
    case 'bool':
      return `CAST(${e} AS BOOLEAN)`;
    case 'date':
      return `CAST(${e} AS DATE)`;
    case 'timestamp':
      return type === 'TIMESTAMP WITH TIME ZONE'
        ? `CAST(epoch_ms(epoch_ms(${e})) AS TIMESTAMP_MS)`
        : `CAST(${e} AS TIMESTAMP_MS)`;
    case 'double':
      return `CAST(${e} AS DOUBLE)`;
    case 'float':
      return `CAST(${e} AS FLOAT)`;
    default:
      throw new GraphArError('unsupported', `GraphAr type \`${storage}\` is none this writer stores`);
  }
}

/** The member type of a list type, or `null` for a type that is not a list. */
const member = (type: string): string | null => (type.endsWith('[]') ? type.slice(0, -2) : null);

/** A tagged text's language, in lower case: the tag of `x`, a `STRUCT(value, lang)`. */
const langOf = (x: string): string => `lower(CAST(struct_extract(${x}, 'lang') AS VARCHAR))`;

/**
 * The column `column` of a vertex type, from the producer's column `e` of the engine's type `type`
 * (`null` when the producer writes none): its values as GraphAr stores them, a set's distinct and
 * sorted, refused when a subject has more than a single column holds or fewer than its shape
 * requires.
 *
 * A tagged text's column is one language's: the producer's `STRUCT(value, lang)` values of that
 * language, their texts. `tags` are all the languages of the column's predicate, as the shape lists
 * them: a value in another is refused, and the shape's minimum counts the values of all of them.
 */
function cell(column: Column, e: string | null, type: string, at: string, tags: readonly string[]): string {
  const inner = member(type);
  let value: string;
  let count: string | null = null;
  let stray: string | null = null;
  if (e !== null && column.lang) {
    const of = inner ?? type;
    if (!of.startsWith('STRUCT')) throw new GraphArError('invalid', `${at}: a tagged text is a STRUCT(value, lang), and this column is ${type}`);
    const list = inner === null ? `CASE WHEN ${e} IS NULL THEN NULL ELSE [${e}] END` : e;
    const mine = `list_transform(list_filter(${list}, lambda x: ${langOf('x')} = ${lit(column.lang)}), lambda x: CAST(struct_extract(x, 'value') AS VARCHAR))`;
    const listed = tags.map(lit).join(', ');
    stray = `coalesce(len(list_filter(${list}, lambda x: ${langOf('x')} NOT IN (${listed}))), 0) > 0`;
    value = column.set
      ? `list_sort(list_distinct(${mine}))`
      : `CASE WHEN len(${mine}) > 1 THEN ${refuse(`${at} has at most one value`)} ELSE ${mine}[1] END`;
    count = `coalesce(len(list_filter(${list}, lambda x: ${langOf('x')} IN (${listed}))), 0)`;
  } else if (e === null) value = 'NULL';
  else if (column.set) {
    const list = inner === null ? `CASE WHEN ${e} IS NULL THEN NULL ELSE [${e}] END` : e;
    const of = inner ?? type;
    value = `list_sort(list_distinct(list_transform(${list}, lambda x: ${item('x', of, column.storage, column.object)})))`;
  } else if (inner !== null) {
    value = `CASE WHEN len(${e}) > 1 THEN ${refuse(`${at} has at most one value`)} ELSE ${item(`${e}[1]`, inner, column.storage, column.object)} END`;
  } else value = item(e, type, column.storage, column.object);
  if (column.min > 0) {
    const n = count ?? (column.set ? `coalesce(len(${value}), 0)` : `CAST(${value} IS NOT NULL AS BIGINT)`);
    value = `CASE WHEN ${n} < ${column.min} THEN ${KEY_ERROR(at, n, column.min)} ELSE ${value} END`;
  }
  // A language the shape does not list is refused first: the value has no place at all.
  return stray === null ? value : `CASE WHEN ${stray} THEN ${refuse(`${at}: a tagged text in a language its shape does not list (${tags.join(', ')})`)} ELSE ${value} END`;
}

/** The refusal of a subject with `n` values of `at` and `min` required, naming the subject. */
const KEY_ERROR = (at: string, n: string, min: number): string =>
  `error('<' || ${ident(KEY)} || ${lit(`> does not conform: ${at} has `)} || ${n} || ${lit(` values, and its shape requires at least ${min}`)})`;

/**
 * **Writes `source` as an Apache GraphAr graph** through `put`, each table copied out of `engine`
 * where its query answers it: per vertex type, its subjects numbered in the order of their
 * `subject` — a vertex's internal id — and its rows asked for and copied a chunk at a time, each
 * chunk a range of subjects of at most {@link WriteOptions.batchSize} at a time, so a producer's GROUP BY holds a
 * batch and not the type; per edge type, its pairs as the two ids, ordered by source and then
 * destination, a part per chunk of sources, with each
 * part's offsets and counts; then `mapping.ttl`, the shape document and the information files, the
 * graph document last, so `attach` reads it back as GraphAr and `rdf` from `@kanzo-tech/graphar/rdf`
 * as RDF.
 *
 * **What is checked is what placing checks**, as `graphar-rdf`'s writer checks it: every table is
 * a type of the shapes and every column a predicate of its type; a subject is one row of its type;
 * a single-valued column has at most one value a subject; every subject has the minimum its shape
 * requires of each column and edge type, and the `rdf:type` of the class its shape fixes, and no
 * other; every edge names a subject of each of its types. A graph that breaks any of them is refused, naming the subject or the
 * column, and its graph document is never put: what was put before is left, uncommitted.
 *
 * @throws {GraphArError} `unknown` for a table, a column or an edge type the shapes do not have;
 *   the engine's refusal, as it came, for a graph that does not conform; a rejection of `put`, as
 *   it came. An abort rejects with the signal's reason.
 */
export async function write(engine: Engine, put: Put, source: Source, options: WriteOptions = {}): Promise<Written> {
  const { name = 'graph', chunkSize = 1 << 20, batchSize = 1 << 16, rowGroupSize = 8192, signal } = options;
  for (const [what, n] of [['chunk size', chunkSize], ['batch size', batchSize], ['row group size', rowGroupSize]] as const) {
    if (!Number.isSafeInteger(n) || n < 1) throw new RangeError(`${what} ${n} is not a count of rows`);
  }
  await initWriter();
  signal?.throwIfAborted();
  const quiet = new AbortController().signal;
  const stop = signal ?? quiet;
  const { shapes, tables } = source;
  const layout = layoutOf(shapes.syntax, shapes.text, name, chunkSize) as Layout;
  const vertexInfos = new Map<string, VertexInfo>();
  const edgeInfos = new Map<string, EdgeInfo>();
  for (const [path, text] of layout.files) {
    if (path.endsWith('.vertex.yml')) {
      const v = parseVertex(text, path);
      vertexInfos.set(v.type, v);
    } else if (path.endsWith('.edge.yml')) {
      const e = parseEdge(text, path);
      edgeInfos.set(edgeName(e), e);
    }
  }

  const run = ++writes;
  const temporary: string[] = [];
  const q = (sql: string): Promise<Table> => engine.query(sql, { signal: stop });
  const putting = (path: string, bytes: Uint8Array): Promise<void> => {
    signal?.throwIfAborted();
    return put(path, bytes, { signal: stop });
  };
  let files = 0;
  /** `select`'s answer copied out as Parquet, and put at `path`. */
  const copy = async (select: string, path: string): Promise<void> => {
    const file = `graphar_write_${run}_${++files}.parquet`;
    await q(`COPY (${select}) TO ${lit(file)} (FORMAT parquet, COMPRESSION snappy, ROW_GROUP_SIZE ${rowGroupSize})`);
    try {
      const bytes = await engine.copyFileToBuffer(file);
      await putting(path, bytes);
    } finally {
      await engine.dropFiles([file]);
    }
  };

  // Each table matched to a type of the shapes, before anything is written.
  const types = layout.vertices.map((v) => v.label);
  tables.schema.nodes.forEach((node, i) => {
    const v = layout.vertices.find((x) => x.label === node.label);
    if (v === undefined) {
      throw new GraphArError('unknown', `the table \`${tables.vertices[i]?.label ?? node.label}\` is no vertex type of the shapes: ${types.join(', ')}`);
    }
    for (const p of node.properties) {
      if (p.iri === undefined || (p.iri === RDF_TYPE && v.class)) continue;
      const of = v.columns.filter((c) => c.predicate === p.iri);
      if (of.length === 0) {
        throw new GraphArError('unknown', `${node.label}.${p.name}: <${p.iri}> is no column of ${node.label} in the shapes`);
      }
      if (p.object !== undefined && !of.some((c) => c.object === p.object)) {
        throw new GraphArError('unknown', `${node.label}.${p.name}: <${p.iri}> has no column of ${p.object} in ${node.label}`);
      }
      if (p.object === undefined && new Set(of.map((c) => c.object)).size > 1) {
        throw new GraphArError(
          'ambiguous',
          `${node.label}.${p.name}: <${p.iri}> has a column of each of ${[...new Set(of.map((c) => c.object))].join(', ')}; say which this is by its \`object\``,
        );
      }
    }
  });
  tables.schema.edges.forEach((edge) => {
    if (!layout.edges.some((e) => e.source === edge.source && e.destination === edge.destination && e.predicate === edge.iri)) {
      throw new GraphArError('unknown', `the edges <${edge.iri ?? ''}> from ${edge.source} to ${edge.destination} are no edge type of the shapes`);
    }
  });

  try {
    // Vertices: each type numbered, then copied a chunk at a time.
    const counts: number[] = [];
    const staged = ident(`graphar_write_${run}_chunk`);
    temporary.push(`graphar_write_${run}_chunk`);
    for (const [i, v] of layout.vertices.entries()) {
      const info = vertexInfos.get(v.label)!;
      const group = info.property_groups[0]!;
      const table = `graphar_write_${run}_v${i}`;
      temporary.push(table);
      const n = tables.schema.nodes.findIndex((x) => x.label === v.label);
      const vertex = ident(VERTEX_INDEX_COL);
      const key = ident(KEY);
      // The type's subjects alone, numbered in their order: the internal ids, and the keys its edges
      // join on — all the write keeps of a type once its chunks are put. Only `subject` is asked of
      // the producer's query, so the engine computes none of its columns here.
      await q(
        n < 0
          ? `CREATE OR REPLACE TEMP TABLE ${ident(table)} AS SELECT NULL::BIGINT AS ${vertex}, NULL::VARCHAR AS ${key} WHERE false`
          : `CREATE OR REPLACE TEMP TABLE ${ident(table)} AS SELECT CAST(row_number() OVER (ORDER BY k) - 1 AS BIGINT) AS ${vertex}, k AS ${key} ` +
              `FROM (SELECT t.subject AS k FROM (${tables.vertices[n]!.sql}) AS t)`,
      );
      const rows = one(await q(`SELECT count(*) AS n FROM ${ident(table)}`));
      counts[i] = rows;
      if (n >= 0 && rows > 0) {
        const node = tables.schema.nodes[n]!;
        const sql = tables.vertices[n]!.sql;
        // A subject is one row: two would be two vertices of one IRI, and a chunk's range of keys
        // below could split them; none would be in no range at all.
        await q(
          `SELECT error(CASE WHEN k IS NULL THEN ${lit(`a row of ${v.label} has no subject`)} ` +
            `ELSE '<' || k || ${lit(`> is more than one row of ${v.label}: a vertex type has one row a subject`)} END) ` +
            `FROM (SELECT ${key} AS k FROM ${ident(table)} GROUP BY 1 HAVING count(*) > 1 OR k IS NULL LIMIT 1)`,
        );
        const described = await q(`DESCRIBE SELECT * FROM (${sql})`);
        const typeOf = new Map<string, string>();
        for (let r = 0; r < described.numRows; r++) {
          typeOf.set(String(described.getChild('column_name')?.get(r)), String(described.getChild('column_type')?.get(r)));
        }
        // The producer's column of a layout column: its predicate's, and of its objects when the
        // producer says (a predicate of several columns has it on each, as checked above).
        const columnOf = (predicate: string, object?: string): string | null =>
          node.properties.find((p) => p.iri === predicate && (object === undefined || p.object === undefined || p.object === object))?.name ?? null;
        const cells = v.columns.map((c) => {
          const from = columnOf(c.predicate, c.object);
          const e = from === null ? null : `t.${ident(from)}`;
          const tags = v.columns.flatMap((x) => (x.predicate === c.predicate && x.lang ? [x.lang] : []));
          return `${cell(c, e, from === null ? 'VARCHAR' : typeOf.get(from) ?? 'VARCHAR', `${v.label}.${c.name}`, tags)} AS ${ident(c.name)}`;
        });
        // The class its shape fixes: every subject has it, and no other `rdf:type`.
        let subject = stored(`t.subject`);
        if (v.class) {
          const typed = columnOf(RDF_TYPE);
          const classes = typed === null ? 'NULL' : member(typeOf.get(typed) ?? '') === null ? `[t.${ident(typed)}]` : `t.${ident(typed)}`;
          subject = `CASE WHEN NOT coalesce(list_contains(${classes}, ${lit(v.class)}), false) THEN error('<' || t.subject || ${lit(`> does not conform: ${v.label} fixes the class <${v.class}>, and it has no such rdf:type`)}) WHEN len(list_filter(${classes}, lambda c: c <> ${lit(v.class)})) > 0 THEN error('<' || t.subject || ${lit(`> has an rdf:type other than <${v.class}>, the class ${v.label} fixes`)}) ELSE ${subject} END`;
        }
        // Each chunk a batch of subjects at a time: the producer's query asked for the batch's range
        // of keys alone, which the engine pushes below a producer's GROUP BY, so what it holds is the
        // batch's rows and not the type's. The batches of a chunk are staged in a table, which the
        // engine spills, and the chunk is copied out of it.
        const batch = Math.min(chunkSize, batchSize);
        const ranges = await q(
          `SELECT ${vertex} // ${chunkSize} AS c, min(${key}) AS lo, max(${key}) AS hi FROM ${ident(table)} ` +
            `GROUP BY ${vertex} // ${chunkSize}, (${vertex} % ${chunkSize}) // ${batch} ORDER BY 1, 2`,
        );
        const columns = [VERTEX_INDEX_COL, 'subject', ...v.columns.map((c) => c.name)].map(ident).join(', ');
        const rowsOf = (lo: unknown, hi: unknown): string =>
          `SELECT ${vertex}, ${subject} AS subject${cells.length ? `, ${cells.join(', ')}` : ''} ` +
          `FROM (SELECT t.*, t.subject AS ${key} FROM (${sql}) AS t WHERE t.subject BETWEEN ${lit(String(lo))} AND ${lit(String(hi))}) AS t ` +
          `JOIN ${ident(table)} USING (${key})`;
        for (let r = 0; r < ranges.numRows; r++) {
          const c = Number(ranges.getChild('c')!.get(r));
          const first = r === 0 || Number(ranges.getChild('c')!.get(r - 1)) !== c;
          const rowsSql = rowsOf(ranges.getChild('lo')!.get(r), ranges.getChild('hi')!.get(r));
          await q(first ? `CREATE OR REPLACE TEMP TABLE ${staged} AS ${rowsSql}` : `INSERT INTO ${staged} ${rowsSql}`);
          const last = r === ranges.numRows - 1 || Number(ranges.getChild('c')!.get(r + 1)) !== c;
          if (last) await copy(`SELECT ${columns} FROM ${staged} ORDER BY ${vertex}`, vertexChunk(info, group, c));
        }
        await q(`DROP TABLE IF EXISTS ${staged}`);
      }
      await putting(vertexCount(info), count(rows));
    }

    // Edges: each type as pairs of ids, ordered by source, a part per chunk of sources.
    const edgesWritten: number[] = [];
    for (const [j, e] of layout.edges.entries()) {
      const info = edgeInfos.get(`${e.source}_${e.label}_${e.destination}`)!;
      const adj = info.adj_lists[0]!;
      const source = layout.vertices.findIndex((v) => v.label === e.source);
      const destination = layout.vertices.findIndex((v) => v.label === e.destination);
      const sources = `graphar_write_${run}_v${source}`;
      const destinations = `graphar_write_${run}_v${destination}`;
      const table = `graphar_write_${run}_e${j}`;
      temporary.push(table);
      const n = tables.schema.edges.findIndex((x) => x.source === e.source && x.destination === e.destination && x.iri === e.predicate);
      const triple = `${e.source} ${e.predicate} ${e.destination}`;
      const pairs =
        n < 0
          ? 'SELECT NULL::VARCHAR AS source, NULL::VARCHAR AS destination WHERE false'
          : `SELECT DISTINCT source, destination FROM (${tables.edges[n]!.sql})`;
      const vertex = ident(VERTEX_INDEX_COL);
      // Each pair as two ids, its part, and its row in the part, ordered by source and destination.
      const src = ident(SRC_INDEX_COL);
      const dst = ident(DST_INDEX_COL);
      // Two statements: DuckDB 1.5 spills each, and runs out of 512 MB with the window over the joins
      // in one (1.7 M pairs of UniProt's human proteome, December 2026).
      const ids = `${table}_ids`;
      temporary.push(ids);
      await q(
        `CREATE OR REPLACE TEMP TABLE ${ident(ids)} AS SELECT ` +
          `CASE WHEN s.${vertex} IS NULL THEN error('<' || p.source || ${lit(`> is not a row of ${e.source}: the edge ${triple}`)}) ELSE s.${vertex} END AS ${src}, ` +
          `CASE WHEN d.${vertex} IS NULL THEN error('<' || p.destination || ${lit(`> is not a row of ${e.destination}: the edge ${triple}`)}) ELSE d.${vertex} END AS ${dst} ` +
          `FROM (${pairs}) AS p LEFT JOIN ${ident(sources)} AS s ON s.${ident(KEY)} = p.source LEFT JOIN ${ident(destinations)} AS d ON d.${ident(KEY)} = p.destination`,
      );
      await q(
        `CREATE OR REPLACE TEMP TABLE ${ident(table)} AS SELECT *, ` +
          `CAST(${src} // ${info.src_chunk_size} AS BIGINT) AS part, ` +
          `CAST(row_number() OVER (PARTITION BY ${src} // ${info.src_chunk_size} ORDER BY ${src}, ${dst}) - 1 AS BIGINT) AS r FROM ${ident(ids)}`,
      );
      await q(`DROP TABLE ${ident(ids)}`);
      if (e.min > 0) {
        await q(
          `SELECT ${KEY_ERROR(triple, 'coalesce(c.n, 0)', e.min)} FROM ${ident(sources)} AS s LEFT JOIN ` +
            `(SELECT ${src} AS id, count(*) AS n FROM ${ident(table)} GROUP BY 1) AS c ON c.id = s.${vertex} ` +
            `WHERE coalesce(c.n, 0) < ${e.min}`,
        );
      }
      edgesWritten[j] = one(await q(`SELECT count(*) AS n FROM ${ident(table)}`));
      const vertices = counts[source]!;
      const size = info.src_chunk_size;
      for (let p = 0; p * size < vertices; p++) {
        const first = p * size;
        const last = Math.min(first + size, vertices);
        const inPart = `${ident(table)} WHERE part = ${p}`;
        const edges = one(await q(`SELECT count(*) AS n FROM ${inPart}`));
        await putting(edgeCount(info, adj, p), count(edges));
        await copy(
          `SELECT o AS ${ident(OFFSET_COL)} FROM (SELECT CAST(0 AS BIGINT) AS o, -1 AS v UNION ALL ` +
            `SELECT CAST(sum(coalesce(c.n, 0)) OVER (ORDER BY r.range) AS BIGINT), r.range FROM range(${first}, ${last}) AS r ` +
            `LEFT JOIN (SELECT ${src} AS v, count(*) AS n FROM ${inPart} GROUP BY 1) AS c ON c.v = r.range) ORDER BY v`,
          offsetChunk(info, adj, p),
        );
        for (let k = 0; k * info.chunk_size < edges; k++) {
          await copy(
            `SELECT ${src}, ${dst} FROM ${inPart} AND r >= ${k * info.chunk_size} AND r < ${(k + 1) * info.chunk_size} ORDER BY r`,
            adjListChunk(info, adj, p, k),
          );
        }
      }
      await putting(edgeVertexCount(info, adj), count(vertices));
      // Put, the type's pairs are needed no more: the next type's are not held beside them.
      await q(`DROP TABLE ${ident(table)}`);
    }

    for (const [path, text] of layout.files) await putting(path, new TextEncoder().encode(text));
    return {
      vertices: layout.vertices.map((v, i) => [v.label, counts[i]!] as const),
      edges: layout.edges.map((e, j) => [`${e.source}_${e.label}_${e.destination}`, edgesWritten[j]!] as const),
    };
  } catch (cause) {
    signal?.throwIfAborted();
    throw cause;
  } finally {
    // A drop the write's own abort interrupts still answers nothing the caller can act on.
    await Promise.all(temporary.map((t) => engine.query(`DROP TABLE IF EXISTS ${ident(t)}`, { signal: quiet }).catch(() => undefined)));
  }
}
