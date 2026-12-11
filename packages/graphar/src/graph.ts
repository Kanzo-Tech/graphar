/**
 * The graph, as a consumer reads it: its types and their properties, and every read as SQL over
 * its views — a vertex, the edges of a type, a property's common values, patterns across types —
 * with no name of the format in sight. The host runs the SQL, on its engine, when and as it
 * wants: nothing here runs a query. Every column a consumer needs it is handed by an object here;
 * it never writes one.
 */

import { GraphArError } from './error.js';

/** What every read that can be stopped takes. */
export interface Signal {
  readonly signal?: AbortSignal;
}

/**
 * An attached Apache GraphAr graph. A vertex is its type and its index within the type, from 0 —
 * GraphAr's internal vertex id — and an edge gives the index of each end within its type. There is
 * no id across types: the specification defines none.
 */
export interface Graph {
  /** In the order of the graph document's `vertices`. */
  readonly vertexTypes: readonly VertexType[];
  /** In the order of the graph document's `edges`. */
  readonly edgeTypes: readonly EdgeType[];
  /** The graph document's `extra_info`, in order: what a reading over the graph looks up in it. */
  readonly extraInfo: readonly (readonly [string, string])[];
  /**
   * The text of a file beside the graph, by its path relative to the graph document's directory,
   * read through the engine as the graph's own files are: what `extra_info` names, read.
   */
  text(path: string, options?: Signal): Promise<string>;
  /**
   * One vertex as SQL: its row of the type's {@link VertexType.table} — the index, then every
   * property by its name — and no row when the type has no vertex of that index.
   */
  vertex(type: string, index: number): { readonly sql: string };
  /**
   * Every edge of an edge type, by {@link EdgeType.name}, as SQL: a row per edge, in the order
   * stored, `src` and `dst` the index of each end within its type, as `UINTEGER`.
   */
  links(edgeType: string): { readonly sql: string };
  /**
   * The most common values of a property of a vertex or an edge type as SQL: a row per value,
   * `value` its text and `count` how many times it occurs, as `DOUBLE`; the members of a list, for
   * a list. At most `limit` rows (10 by default), the most common first.
   */
  values(type: string, property: string, options?: { readonly limit?: number }): { readonly sql: string };
  /**
   * A fixed-length pattern across types — vertex, edge, vertex, … — as one SQL query, the way
   * SQL/PGQ's `GRAPH_TABLE (… MATCH … COLUMNS …)` reads: a row per match, a column per entry of
   * `columns`, each `variable.property` and named so (`"u.name"`), or a vertex's bare variable for
   * its index within its type, named by the variable (`"u"`), which is what a {@link Graph.reach}
   * predicate over that type is applied to. Without `columns`, every property of every named
   * element. A `where` is SQL over the element's own columns, by their bare names.
   */
  match(pattern: Pattern, options?: { readonly columns?: readonly string[] }): { readonly sql: string; readonly columns: readonly Column[] };
  /**
   * The vertices of `to` that some vertex of `from.type` satisfying `from.where` reaches, as a
   * predicate over `to`'s {@link VertexType.table}: what a filter on one type is on another. The
   * path is the one shortest path between the two types; when there are several, `via` names it,
   * a {@link Pattern} from `from.type` to `to`. The same type is the filter itself.
   */
  reach(from: { readonly type: string; readonly where: string }, to: string, options?: { readonly via?: Pattern }): string;
  /** Detaches the graph, once nothing else on the engine holds it. A second call does nothing. */
  detach(): Promise<void>;
  /** {@link Graph.detach}, for `await using`. */
  [Symbol.asyncDispose](): Promise<void>;
}

/** A vertex type. */
export interface VertexType {
  readonly type: string;
  readonly count: number;
  /** The relation to query, quoted for a `FROM`: the index, then every property. */
  readonly table: string;
  /** The column of the index within the type, unquoted. */
  readonly index: string;
  /** In the order of the type's property groups. */
  readonly properties: readonly Property[];
}

/** An edge type: GraphAr's triple of source type, edge type and destination type. */
export interface EdgeType {
  /** What names the type in a read: GraphAr's `<srcType>_<edgeType>_<dstType>`. */
  readonly name: string;
  readonly edgeType: string;
  readonly srcType: string;
  readonly dstType: string;
  readonly count: number;
  readonly directed: boolean;
  /** The relation to query, quoted for a `FROM`: the two ends, then every property. */
  readonly table: string;
  /** The column of the source's index within {@link EdgeType.srcType}, unquoted. */
  readonly src: string;
  /** The column of the destination's index within {@link EdgeType.dstType}, unquoted. */
  readonly dst: string;
  readonly properties: readonly Property[];
}

/**
 * A property: a column of its type's {@link VertexType.table} of the same name. `T` narrows what it
 * holds: {@link isTemporal} answers a `Property<Temporal>`, which is what a part that draws a time
 * takes.
 */
export interface Property<T extends DataType = DataType> extends Typed<T> {
  readonly name: string;
  /** The column's DuckDB type: `VARCHAR`, `BIGINT[]`. */
  readonly type: string;
  /**
   * What the column holds, in GraphAr's words: never read from {@link Property.type}, which is only
   * how the engine stores it (a `year` is an `INTEGER`). A list's is its members'.
   */
  readonly dataType: T;
  readonly primary: boolean;
  readonly nullable: boolean;
  /** A GraphAr `list` or `set`: the column is a DuckDB list. */
  readonly list: boolean;
  /** Absent for a list, a user-defined type, and a type with no rows. */
  readonly stats?: Stats;
}

/** The numbers: GraphAr's integers and IEEE 754 floats. */
export const NUMERIC = ['int32', 'int64', 'float', 'double'] as const;
/**
 * The times, each its own grain: a `date` is a day, a `timestamp` an instant in milliseconds, a
 * `time` a time of day, and a `year` (user-defined, an `xsd:gYear`) a year.
 */
export const TEMPORAL = ['date', 'timestamp', 'time', 'year'] as const;
/** The texts: a `string`, and a `langString` (user-defined, an `rdf:langString`), a text and its language. */
export const TEXTUAL = ['string', 'langString'] as const;

/**
 * **A property's data type, closed**, by family. The specification's own (format.md, *Property Data
 * Types*), and the user-defined types the writer declares through the version (`gar/v1
 * (langString,year)`), each in the family it belongs to. `unknown` is a user-defined type this
 * library does not define: GraphAr gives it no meaning, so neither does a reader.
 *
 * A union and not a `string`, so that a part takes the family it can draw (`Property<Temporal>`)
 * and a `switch` over a family is exhaustive: a type added here fails to compile wherever it is not
 * handled, instead of falling through a default.
 */
export type DataType = Numeric | Temporal | Textual | 'bool' | 'unknown';
export type Numeric = (typeof NUMERIC)[number];
export type Temporal = (typeof TEMPORAL)[number];
export type Textual = (typeof TEXTUAL)[number];

/** Every {@link DataType}. */
export const DATA_TYPES: readonly DataType[] = [...NUMERIC, ...TEMPORAL, ...TEXTUAL, 'bool', 'unknown'];

/** Anything that states a {@link DataType}: a {@link Property}, or a reader's own column of one. */
export interface Typed<T extends DataType = DataType> {
  readonly dataType: T;
}

const within =
  <T extends DataType>(family: readonly T[]) =>
  <P extends Typed>(p: P): p is P & Typed<T> =>
    (family as readonly DataType[]).includes(p.dataType);

/** Whether a property, or anything typed like one, holds numbers. */
export const isNumeric = within(NUMERIC);
/** Whether a property, or anything typed like one, holds times. */
export const isTemporal = within(TEMPORAL);
/** Whether a property, or anything typed like one, holds texts. */
export const isTextual = within(TEXTUAL);

/**
 * What the chunks' Parquet `Statistics` say of a property, never read from a value. A count some
 * chunk does not carry is absent.
 */
export interface Stats {
  readonly nulls?: number;
  /** The least value, as text. */
  readonly min?: string;
  /** The greatest value, as text. */
  readonly max?: string;
  /**
   * How many distinct values: exact when the chunks say so, otherwise between the largest chunk's
   * count and their sum.
   */
  readonly distinct?: { readonly exact: number } | { readonly atLeast: number; readonly atMost: number };
}

/** A vertex in a {@link Pattern}. */
export interface VertexPattern {
  /** The variable a column or a `where` names it by. */
  readonly as?: string;
  readonly type: string;
  /** SQL over the type's columns, by their bare names. */
  readonly where?: string;
}

/** An edge in a {@link Pattern}, between the vertices before and after it. */
export interface EdgePattern {
  readonly as?: string;
  /** GraphAr's `edge_type`; the vertices beside it say which source and destination. */
  readonly edge: string;
  /** `out` (the default): from the vertex before to the vertex after; `in`: the other way. */
  readonly direction?: 'out' | 'in';
  readonly where?: string;
}

/** Vertex, edge, vertex, …: a fixed path, as SQL/PGQ's `MATCH (p:Person)-[:knows]->(q:Person)`. */
export type Pattern = readonly (VertexPattern | EdgePattern)[];

/** A column of {@link Graph.match}'s answer. */
export interface Column {
  /** Its name in the answer: `u.name`, or `u` for a vertex's index. */
  readonly name: string;
  readonly variable: string;
  /** The property it reads; absent for a vertex's index within its type. */
  readonly property?: Property;
}

/** A quoted SQL identifier. */
const ident = (name: string): string => `"${name.replace(/"/g, '""')}"`;

/** What {@link graphOf} is built from: the attachment's types, its files and the detach. */
export interface Parts {
  readonly extraInfo: readonly (readonly [string, string])[];
  readonly texts: (paths: readonly string[], signal: AbortSignal | undefined) => Promise<string[]>;
  readonly vertexTypes: readonly VertexType[];
  readonly edgeTypes: readonly EdgeType[];
  readonly detach: () => Promise<void>;
}

/** The reserved prefix of a variable {@link Graph.match} names itself. */
const HIDDEN = '__graphar_';

type Element =
  | { readonly kind: 'vertex'; readonly alias: string; readonly named: boolean; readonly of: VertexType; readonly where?: string | undefined }
  | { readonly kind: 'edge'; readonly alias: string; readonly named: boolean; readonly of: EdgeType; readonly near: string; readonly far: string; readonly where?: string | undefined };

/** The {@link Graph} over an attached graph's views. */
export function graphOf({ extraInfo, texts, vertexTypes, edgeTypes, detach }: Parts): Graph {
  const vertexType = (type: string): VertexType => {
    const v = vertexTypes.find((t) => t.type === type);
    if (!v) throw new GraphArError('unknown', `the graph has no vertex type \`${type}\``);
    return v;
  };
  const edgeType = (name: string): EdgeType => {
    const e = edgeTypes.find((t) => t.name === name);
    if (!e) throw new GraphArError('unknown', `the graph has no edge type \`${name}\``);
    return e;
  };
  const limitOf = (limit: number | undefined, fallback: number): number => {
    const n = limit ?? fallback;
    if (!Number.isSafeInteger(n) || n < 0) throw new RangeError(`limit ${n} is not a count`);
    return n;
  };

  /** The pattern as joins: each element's relation and alias, and the join that reaches it. */
  const elements = (pattern: Pattern): Element[] => {
    if (pattern.length % 2 === 0) throw new TypeError('a pattern is vertex, edge, vertex, …: an odd number of elements');
    const aliases = new Set<string>();
    const aliasOf = (as: string | undefined, i: number): string => {
      if (as === undefined) return `${HIDDEN}${i}`;
      if (as.startsWith(HIDDEN)) throw new TypeError(`\`${as}\`: a variable does not start with \`${HIDDEN}\``);
      if (aliases.has(as)) throw new TypeError(`\`${as}\` names two elements of the pattern`);
      aliases.add(as);
      return as;
    };
    return pattern.map((element, i): Element => {
      if (i % 2 === 0) {
        if (!('type' in element)) throw new TypeError(`element ${i} of a pattern is a vertex: it has a \`type\``);
        return { kind: 'vertex', alias: aliasOf(element.as, i), named: element.as !== undefined, of: vertexType(element.type), where: element.where };
      }
      if (!('edge' in element)) throw new TypeError(`element ${i} of a pattern is an edge: it has an \`edge\``);
      const before = (pattern[i - 1] as VertexPattern).type;
      const after = (pattern[i + 1] as VertexPattern).type;
      const out = (element.direction ?? 'out') === 'out';
      const [srcType, dstType] = out ? [before, after] : [after, before];
      const of = edgeTypes.find((e) => e.srcType === srcType && e.edgeType === element.edge && e.dstType === dstType);
      if (!of) throw new GraphArError('unknown', `the graph has no edge type \`${element.edge}\` from \`${srcType}\` to \`${dstType}\``);
      return {
        kind: 'edge', alias: aliasOf(element.as, i), named: element.as !== undefined, of, where: element.where,
        near: out ? of.src : of.dst, far: out ? of.dst : of.src,
      };
    });
  };

  /** `FROM … JOIN …` over the elements, each filtered by its own `where` before it joins. */
  const from = (chain: readonly Element[]): string =>
    chain
      .map((el, i) => {
        const relation = el.where === undefined ? el.of.table : `(SELECT * FROM ${el.of.table} WHERE (${el.where}))`;
        const at = `${relation} AS ${ident(el.alias)}`;
        if (i === 0) return `FROM ${at}`;
        const prev = chain[i - 1]!;
        const on =
          el.kind === 'edge'
            ? `${ident(el.alias)}.${ident(el.near)} = ${ident(prev.alias)}.${ident((prev.of as VertexType).index)}`
            : `${ident(el.alias)}.${ident(el.of.index)} = ${ident(prev.alias)}.${ident((prev as Extract<Element, { kind: 'edge' }>).far)}`;
        return `JOIN ${at} ON ${on}`;
      })
      .join(' ');

  /** The one shortest path between two vertex types, as a pattern, or why there is none. */
  const shortest = (source: string, target: string): Pattern => {
    type Step = { readonly to: string; readonly edge: EdgeType; readonly direction: 'out' | 'in' };
    const steps = (type: string): Step[] =>
      edgeTypes.flatMap((e) => [
        ...(e.srcType === type ? [{ to: e.dstType, edge: e, direction: 'out' as const }] : []),
        ...(e.dstType === type ? [{ to: e.srcType, edge: e, direction: 'in' as const }] : []),
      ]);
    // Breadth first, counting the shortest paths into each type; one predecessor is kept, which is
    // the path whenever the count is 1.
    const paths = new Map<string, number>([[source, 1]]);
    const back = new Map<string, { readonly from: string; readonly step: Step }>();
    let frontier = [source];
    while (frontier.length > 0 && !paths.has(target)) {
      const next = new Map<string, number>();
      for (const type of frontier) {
        for (const step of steps(type)) {
          if (paths.has(step.to)) continue;
          next.set(step.to, (next.get(step.to) ?? 0) + paths.get(type)!);
          if (!back.has(step.to)) back.set(step.to, { from: type, step });
        }
      }
      for (const [type, n] of next) paths.set(type, n);
      frontier = [...next.keys()];
    }
    const n = paths.get(target);
    if (n === undefined) throw new GraphArError('unknown', `no path joins \`${source}\` to \`${target}\``);
    if (n > 1) throw new GraphArError('ambiguous', `${n} shortest paths join \`${source}\` to \`${target}\`: \`via\` names one`);
    const pattern: (VertexPattern | EdgePattern)[] = [{ type: target }];
    for (let at = target; at !== source; ) {
      const { from: prev, step } = back.get(at)!;
      pattern.unshift({ type: prev }, { edge: step.edge.edgeType, direction: step.direction });
      at = prev;
    }
    return pattern;
  };

  const graph: Graph = {
    vertexTypes,
    edgeTypes,
    extraInfo,
    text: async (path, options = {}) => (await texts([path], options.signal))[0]!,

    vertex(type, index) {
      const v = vertexType(type);
      if (!Number.isSafeInteger(index)) throw new RangeError(`index ${index} is not an integer`);
      return { sql: `SELECT * FROM ${v.table} WHERE ${ident(v.index)} = ${index}` };
    },

    links(name) {
      const e = edgeType(name);
      return { sql: `SELECT CAST(${ident(e.src)} AS UINTEGER) AS src, CAST(${ident(e.dst)} AS UINTEGER) AS dst FROM ${e.table}` };
    },

    values(type, property, options = {}) {
      const limit = limitOf(options.limit, 10);
      const of = vertexTypes.find((t) => t.type === type) ?? edgeTypes.find((t) => t.name === type);
      if (!of) throw new GraphArError('unknown', `the graph has no vertex or edge type \`${type}\``);
      const p = of.properties.find((q) => q.name === property);
      if (!p) throw new GraphArError('unknown', `\`${type}\` has no property \`${property}\``);
      const column = ident(p.name);
      const rows = p.list ? `(SELECT unnest(${column}) AS ${column} FROM ${of.table})` : of.table;
      return {
        sql: `SELECT CAST(${column} AS VARCHAR) AS value, CAST(count(*) AS DOUBLE) AS count FROM ${rows}
          WHERE ${column} IS NOT NULL GROUP BY 1 ORDER BY count DESC, value LIMIT ${limit}`,
      };
    },

    match(pattern, options = {}) {
      const chain = elements(pattern);
      const named = chain.filter((el) => el.named);
      const columns: Column[] = (options.columns ?? named.flatMap((el) => el.of.properties.map((p) => `${el.alias}.${p.name}`))).map((name) => {
        const dot = name.indexOf('.');
        const variable = dot < 0 ? name : name.slice(0, dot);
        const el = named.find((x) => x.alias === variable);
        if (!el || (dot < 0 && el.kind !== 'vertex')) {
          throw new GraphArError('unknown', `\`${name}\` is not \`variable.property\`, nor a vertex variable, of the pattern`);
        }
        if (dot < 0) return { name, variable };
        const property = el.of.properties.find((p) => p.name === name.slice(dot + 1));
        if (!property) throw new GraphArError('unknown', `\`${variable}\` has no property \`${name.slice(dot + 1)}\``);
        return { name, variable, property };
      });
      const index = (variable: string) => (named.find((x) => x.alias === variable)!.of as VertexType).index;
      const list = columns.map(
        (c) => `${ident(c.variable)}.${ident(c.property?.name ?? index(c.variable))} AS ${ident(c.name)}`,
      );
      return { sql: `SELECT ${list.length === 0 ? 'count(*) AS n' : list.join(', ')} ${from(chain)}`, columns };
    },

    reach(source, to, options = {}) {
      const target = vertexType(to);
      vertexType(source.type);
      const path = options.via ?? (source.type === to ? undefined : shortest(source.type, to));
      if (path === undefined) return `(${source.where})`;
      const first = path[0] as VertexPattern | undefined;
      const last = path[path.length - 1] as VertexPattern | undefined;
      if (first?.type !== source.type || last?.type !== to) {
        throw new TypeError(`\`via\` runs from \`${source.type}\` to \`${to}\`: its first vertex is one and its last the other`);
      }
      const where = first.where === undefined ? source.where : `(${first.where}) AND (${source.where})`;
      const chain = elements([{ ...first, where }, ...path.slice(1)]);
      // The last vertex joins only to be filtered: its index is the last edge's far end.
      const end = chain[chain.length - 1]!;
      const reached =
        end.where === undefined && chain.length > 1
          ? (() => {
              const edge = chain[chain.length - 2] as Extract<Element, { kind: 'edge' }>;
              return { chain: chain.slice(0, -1), column: `${ident(edge.alias)}.${ident(edge.far)}` };
            })()
          : { chain, column: `${ident(end.alias)}.${ident(target.index)}` };
      return `${ident(target.index)} IN (SELECT ${reached.column} ${from(reached.chain)})`;
    },

    detach,
    [Symbol.asyncDispose]: detach,
  };
  return graph;
}
