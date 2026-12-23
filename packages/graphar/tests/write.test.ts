/**
 * `@kanzo-tech/graphar/write`: `people.ttl` as the typed tables a producer hands over — a vertex
 * type's subjects with a typed column a property, an edge type's pairs — written by the engine's own
 * `COPY` into a directory, attached back on a native DuckDB, and read as RDF: every triple of
 * `people.ttl`, under each of its shape documents.
 */

import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve as resolvePath } from 'node:path';

import type { Quad } from '@rdfjs/types';
import { Parser } from 'n3';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { attach } from '../src/index.js';
import { rdf, type Shapes } from '../src/rdf.js';
import { initWriter, type Put, type Tables, write } from '../src/write.js';
import { engine } from './engine.js';
import { line, lines } from './nt.js';

const DATA = resolvePath(import.meta.dirname, '../../../crates/graphar-rdf/tests/data');
const XSD = 'http://www.w3.org/2001/XMLSchema#';
const EX = 'https://example.org/';
const FOAF = 'http://xmlns.com/foaf/0.1/';
const SCHEMA = 'https://schema.org/';
const RDF_TYPE = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#type';

const temporary: string[] = [];
afterAll(() => Promise.all(temporary.map((d) => rm(d, { recursive: true, force: true }))));
beforeAll(async () => {
  await initWriter(await readFile(resolvePath(import.meta.dirname, '../pkg/graphar_rdf_wasm_bg.wasm')));
});

const people = async (): Promise<Quad[]> => new Parser().parse(await readFile(join(DATA, 'people.ttl'), 'utf8'));

/** A tagged text, as a producer's table holds one. */
const tagged = (value: string, lang: string): string => `{'value': '${value}', 'lang': '${lang}'}::STRUCT(value VARCHAR, lang VARCHAR)`;

/** `people.ttl` as typed tables: what a program's plan answers for it. */
function tables(change: { personName?: string; acmeName?: string } = {}): Tables {
  // `foaf:name` as one value a subject, or — with a second name for alice — as a list.
  const name = (value: string | undefined): string =>
    change.personName === undefined ? `${value ?? 'NULL'}::VARCHAR` : value === undefined ? 'NULL::VARCHAR[]' : value.startsWith('[') ? value : `[${value}]`;
  const person = (
    s: string,
    cols: { fname?: string; sname?: string; age?: number; height?: number; born?: string; joined?: string; graduated?: string; seen?: string; active?: boolean; nick?: string; motto?: string; homepage?: string; tag?: string },
  ) =>
    `SELECT '${EX}${s}' AS subject, '${EX}Person' AS type, ${name(cols.fname)} AS fname, ${cols.sname ?? 'NULL'}::VARCHAR AS sname, ` +
    `${cols.age ?? 'NULL'}::BIGINT AS age, ${cols.height ?? 'NULL'}::DOUBLE AS height, ${cols.born ?? 'NULL'}::DATE AS born, ` +
    `${cols.joined ?? 'NULL'}::TIMESTAMPTZ AS joined, ${cols.graduated ?? 'NULL'}::VARCHAR AS graduated, ${cols.seen ?? 'NULL'}::TIMESTAMP AS seen, ` +
    `${cols.active ?? 'NULL'}::BOOLEAN AS active, ${cols.nick ?? 'NULL'}::STRUCT(value VARCHAR, lang VARCHAR)[] AS nick, ` +
    `${cols.motto ?? 'NULL'}::STRUCT(value VARCHAR, lang VARCHAR) AS motto, ${cols.homepage ?? 'NULL'}::VARCHAR AS homepage, ${cols.tag ?? 'NULL'}::VARCHAR[] AS tag`;
  const persons = [
    person('alice', {
      fname: change.personName ?? `'Alice'`, sname: `'Alice Liddell'`, age: 30, height: 1.68, born: `'1990-05-01'`,
      joined: `'2020-03-01 09:30:00+00'`, graduated: `'2012'`, seen: `'2024-01-31 18:45:00'`, active: true,
      nick: `[${tagged('Al', 'en')}, ${tagged('Ali', 'es')}]`, motto: tagged('Curiouser', 'en'), homepage: `'https://alice.example'`, tag: `['a', 'b']`,
    }),
    person('bob', { fname: `'Bob'`, age: 31, height: 1.8, born: `'1985-11-01'`, joined: `'2021-06-15 08:00:00.250+00'`, active: false }),
    person('carol', { fname: `'Carol'`, age: 25 }),
    person('dave', { age: 41, graduated: `'0999'` }),
  ].join(' UNION ALL ');
  const pairs = (rows: [string, string][]) => rows.map(([s, o]) => `SELECT '${EX}${s}' AS source, '${EX}${o}' AS destination`).join(' UNION ALL ');
  return {
    schema: {
      nodes: [
        {
          label: 'Person',
          properties: [
            { name: 'type', iri: RDF_TYPE }, { name: 'fname', iri: `${FOAF}name` }, { name: 'sname', iri: `${SCHEMA}name` },
            { name: 'age', iri: `${EX}age` }, { name: 'height', iri: `${EX}height` }, { name: 'born', iri: `${EX}born` },
            { name: 'joined', iri: `${EX}joined` }, { name: 'graduated', iri: `${EX}graduated` }, { name: 'seen', iri: `${EX}seen` },
            { name: 'active', iri: `${EX}active` }, { name: 'nick', iri: `${EX}nick` }, { name: 'motto', iri: `${EX}motto` },
            { name: 'homepage', iri: `${EX}homepage` }, { name: 'tag', iri: `${EX}tag` },
          ],
        },
        { label: 'Organization', properties: [{ name: 'type', iri: RDF_TYPE }, { name: 'name', iri: `${SCHEMA}name` }, { name: 'founded', iri: `${EX}founded` }] },
      ],
      edges: [
        { source: 'Person', destination: 'Person', iri: `${EX}knows` },
        { source: 'Person', destination: 'Organization', iri: `${EX}worksFor` },
      ],
    },
    vertices: [
      { label: 'Person', sql: `SELECT * FROM (${persons}) ORDER BY subject` },
      { label: 'Organization', sql: `SELECT '${EX}acme' AS subject, '${EX}Organization' AS type, ${change.acmeName ?? tagged('ACME', 'en')} AS name, 1999::INTEGER AS founded` },
    ],
    edges: [
      { label: 'knows', sql: pairs([['alice', 'bob'], ['alice', 'carol'], ['bob', 'alice'], ['carol', 'dave']]) },
      { label: 'worksFor', sql: pairs([['alice', 'acme'], ['carol', 'acme']]) },
    ],
  };
}

/** A directory, and the `put` that writes into it. */
async function directory(): Promise<{ dir: string; put: Put; paths: string[] }> {
  const dir = await mkdtemp(join(tmpdir(), 'graphar-write-'));
  temporary.push(dir);
  const paths: string[] = [];
  const put: Put = async (path, bytes) => {
    paths.push(path);
    await mkdir(dirname(join(dir, path)), { recursive: true });
    await writeFile(join(dir, path), bytes);
  };
  return { dir, put, paths };
}

describe.each([
  ['shacl', 'people.shacl.ttl'],
  ['shexc', 'people.shex'],
  ['shexj', 'people.shex.json'],
] as const)('write with %s, read back with attach', (syntax, file) => {
  it('gives back every triple, in canonical form, the graph document put last', async () => {
    const shapes: Shapes = { syntax, text: await readFile(join(DATA, file), 'utf8') };
    const { dir, put, paths } = await directory();
    const written = await write(await engine(), put, { shapes, tables: tables() }, { chunkSize: 2 });
    expect(written).toEqual({
      vertices: [['Organization', 1], ['Person', 4]],
      edges: [['Person_knows_Person', 4], ['Person_worksFor_Organization', 2]],
    });
    expect(paths.at(-1)).toBe('graph.graph.yml');
    expect(paths).toContain('vertex/Person/properties/chunk1');

    const e = await engine();
    await using g = await attach(e, `written_${syntax}`, (ps) => ps.map((p) => `${dir}/${p}`), { entry: 'graph.graph.yml' });
    const back = await lines(e, (await rdf(g))!.match().sql);
    const given = (await people())
      .map(line)
      .map((l) => l.replace(`"031"^^<${XSD}integer>`, `"31"^^<${XSD}integer>`).replace(`"0"^^<${XSD}boolean>`, `"false"^^<${XSD}boolean>`));
    expect(back.sort()).toEqual(given.sort());
    expect((await rdf(g))!.shapes).toEqual(shapes);
  });
});

describe('write refuses', () => {
  const shacl = async (): Promise<Shapes> => ({ syntax: 'shacl', text: await readFile(join(DATA, 'people.shacl.ttl'), 'utf8') });

  it('two values of a single-valued column, and puts no graph document', async () => {
    const { put, paths } = await directory();
    const err = await write(await engine(), put, { shapes: await shacl(), tables: tables({ personName: `['Alice', 'Ally']` }) }).catch((x: unknown) => x);
    expect(String(err)).toContain('has at most one value');
    expect(paths).not.toContain('graph.graph.yml');
  });

  it('a subject without what its shape requires: an Organization with no name', async () => {
    const { put, paths } = await directory();
    const shapes: Shapes = { syntax: 'shexc', text: await readFile(join(DATA, 'people.shex'), 'utf8') };
    const err = await write(await engine(), put, { shapes, tables: tables({ acmeName: 'NULL::STRUCT(value VARCHAR, lang VARCHAR)' }) }).catch((x: unknown) => x);
    expect(String(err)).toContain('<https://example.org/acme> does not conform');
    expect(paths).not.toContain('graph.graph.yml');
  });

  it('a tagged text in a language its shape does not list', async () => {
    const shapes: Shapes = { syntax: 'shexc', text: await readFile(join(DATA, 'people.shex'), 'utf8') };
    const { put, paths } = await directory();
    const err = await write(await engine(), put, { shapes, tables: tables({ acmeName: tagged('ACME', 'fr') }) }).catch((x: unknown) => x);
    expect(String(err)).toContain('Organization.name_en: a tagged text in a language its shape does not list (en)');
    expect(paths).not.toContain('graph.graph.yml');
  });

  it('a table that is no type of the shapes, before anything is put', async () => {
    const { put, paths } = await directory();
    const given = tables();
    const renamed: Tables = { ...given, schema: { ...given.schema, nodes: [given.schema.nodes[0]!, { ...given.schema.nodes[1]!, label: 'Company' }] } };
    const err = await write(await engine(), put, { shapes: await shacl(), tables: renamed }).catch((x: unknown) => x);
    expect(err).toMatchObject({ name: 'GraphArError', code: 'unknown' });
    expect(paths).toEqual([]);
  });

  it('a subject that is more than one row of its type, and puts no graph document', async () => {
    const { put, paths } = await directory();
    const given = tables();
    const twice: Tables = { ...given, vertices: [{ label: 'Person', sql: `SELECT * FROM (${given.vertices[0]!.sql}) UNION ALL SELECT * FROM (${given.vertices[0]!.sql}) WHERE subject = '${EX}bob'` }, given.vertices[1]!] };
    const err = await write(await engine(), put, { shapes: await shacl(), tables: twice }).catch((x: unknown) => x);
    expect(String(err)).toContain(`<${EX}bob> is more than one row of Person`);
    expect(paths).not.toContain('graph.graph.yml');
  });

  it('a put that rejects, with its reason', async () => {
    const put: Put = async () => {
      throw new Error('the store is full');
    };
    const err = await write(await engine(), put, { shapes: await shacl(), tables: tables() }, { chunkSize: 1 }).catch((x: unknown) => x);
    expect(String(err)).toContain('the store is full');
  });
});

/** A blank-node shape (`sh:nodeKind sh:BlankNode`), the shapes and data of `round_trip.rs`. */
describe('write and read back blank nodes', () => {
  it('gives back a blank-node shape, its edges and a column of blank nodes as blank nodes', async () => {
    const test = await readFile(resolvePath(import.meta.dirname, '../../../crates/graphar-rdf/tests/round_trip.rs'), 'utf8');
    const constant = (name: string) => new RegExp(`${name}: &str = r#"([^]*?)"#;`).exec(test)![1]!;
    const shapes: Shapes = { syntax: 'shacl', text: constant('BLANK_SHACL') };
    const blank: Tables = {
      schema: {
        nodes: [
          { label: 'Person', properties: [{ name: 'type', iri: RDF_TYPE }, { name: 'name', iri: `${FOAF}name` }, { name: 'homepage', iri: `${EX}homepage` }, { name: 'note', iri: `${EX}note` }] },
          { label: 'Address', properties: [{ name: 'type', iri: RDF_TYPE }, { name: 'city', iri: `${EX}city` }] },
        ],
        edges: [
          { source: 'Person', destination: 'Address', iri: `${EX}address` },
          { source: 'Address', destination: 'Person', iri: `${EX}resident` },
        ],
      },
      vertices: [
        {
          label: 'Person',
          sql: `SELECT * FROM (VALUES ('${EX}alice', '${EX}Person', 'Alice', 'https://alice.example', '_:n'), ('${EX}bob', '${EX}Person', NULL, NULL, NULL)) AS t(subject, type, name, homepage, note)`,
        },
        { label: 'Address', sql: `SELECT * FROM (VALUES ('_:a1', '${EX}Address', 'Oxford'), ('_:a2', '${EX}Address', NULL)) AS t(subject, type, city)` },
      ],
      edges: [
        { label: 'address', sql: `SELECT * FROM (VALUES ('${EX}alice', '_:a1'), ('${EX}bob', '_:a2')) AS t(source, destination)` },
        { label: 'resident', sql: `SELECT * FROM (VALUES ('_:a1', '${EX}alice'), ('_:a1', '${EX}bob'), ('_:a2', '${EX}bob')) AS t(source, destination)` },
      ],
    };
    const { dir, put } = await directory();
    await write(await engine(), put, { shapes, tables: blank }, { chunkSize: 2 });

    const e = await engine();
    await using g = await attach(e, 'written_blank', (ps) => ps.map((p) => `${dir}/${p}`), { entry: 'graph.graph.yml' });
    const back = await lines(e, (await rdf(g))!.match().sql);
    // The labels are kept, so the round trip is equality, not only isomorphism.
    expect(back.sort()).toEqual(new Parser({ blankNodePrefix: '' }).parse(constant('BLANK_DATA')).map(line).sort());
    expect(back.some((l) => l.startsWith('_:'))).toBe(true);
    expect((await rdf(g))!.vertexTypes.find((v) => v.type === 'Address')!.properties[0]!.termType).toBe('BlankNode');
  });
});

describe('a predicate of several columns', () => {
  // `ex:year` is an integer for one paper and a text for another: two columns, one predicate.
  const shapes: Shapes = {
    syntax: 'shexc',
    text: `PREFIX ex: <${EX}>
PREFIX xsd: <${XSD}>
<${EX}shapes/Paper> { ex:year xsd:integer ? ; ex:year xsd:string ? }`,
  };
  const tables = (object: { int?: string; text?: string }): Tables => ({
    schema: {
      nodes: [
        {
          label: 'Paper',
          properties: [
            { name: 'year_n', iri: `${EX}year`, ...(object.int === undefined ? {} : { object: object.int }) },
            { name: 'year_t', iri: `${EX}year`, ...(object.text === undefined ? {} : { object: object.text }) },
          ],
        },
      ],
      edges: [],
    },
    vertices: [
      {
        label: 'Paper',
        sql: `SELECT '${EX}p1' AS subject, 2001::BIGINT AS year_n, NULL::VARCHAR AS year_t UNION ALL SELECT '${EX}p2', NULL, 'circa 2001'`,
      },
    ],
    edges: [],
  });

  it('fills each column from the property of its objects', async () => {
    const { dir, put } = await directory();
    await write(await engine(), put, { shapes, tables: tables({ int: `${XSD}integer`, text: `${XSD}string` }) });
    const e = await engine();
    await using g = await attach(e, 'years', (ps) => ps.map((p) => `${dir}/${p}`), { entry: 'graph.graph.yml' });
    const back = await lines(e, (await rdf(g))!.match().sql);
    expect(back.sort()).toEqual([
      `<${EX}p1> <${EX}year> "2001"^^<${XSD}integer>`,
      `<${EX}p2> <${EX}year> "circa 2001"`,
    ]);
  });

  it('refuses a property that does not say which column it is, before anything is put', async () => {
    const { put, paths } = await directory();
    const err = await write(await engine(), put, { shapes, tables: tables({ int: `${XSD}integer` }) }).catch((x: unknown) => x);
    expect(err).toMatchObject({ name: 'GraphArError', code: 'ambiguous' });
    expect(paths).toEqual([]);
  });
});

/** A type of more subjects than the write asks its producer for at a time: one chunk, of 10 batches. */
describe('write a vertex type larger than a batch', () => {
  it('numbers and copies every subject once, in order, in the row groups asked for', async () => {
    const shapes: Shapes = { syntax: 'shexc', text: await readFile(join(DATA, 'people.shex'), 'utf8') };
    const { dir, put, paths } = await directory();
    // As a producer pivots triples: a GROUP BY a subject, so the batch's range is pushed below it.
    const persons =
      `SELECT subject, any_value(type) AS type, min(age) AS age FROM (SELECT '${EX}p' || lpad(i::VARCHAR, 6, '0') AS subject, ` +
      `'${EX}Person' AS type, i AS age FROM range(5000) AS r(i)) GROUP BY subject`;
    const given: Tables = {
      schema: { nodes: [{ label: 'Person', properties: [{ name: 'type', iri: RDF_TYPE }, { name: 'age', iri: `${EX}age` }] }], edges: [] },
      vertices: [{ label: 'Person', sql: persons }],
      edges: [],
    };
    const written = await write(await engine(), put, { shapes, tables: given }, { batchSize: 512, rowGroupSize: 2048 });
    expect(written.vertices).toContainEqual(['Person', 5000]);
    const chunk = paths.filter((p) => p.startsWith('vertex/Person/properties/'));
    expect(chunk).toHaveLength(1);
    const file = `${dir}/${chunk[0]}`;
    const e = await engine();
    const [rows] = await e.rows(
      `SELECT count(*)::INTEGER AS n, count(DISTINCT _graphArVertexIndex)::INTEGER AS ids, max(_graphArVertexIndex)::INTEGER AS last, ` +
        `count(*) FILTER (WHERE age <> _graphArVertexIndex)::INTEGER AS misplaced FROM read_parquet('${file}')`,
    );
    expect(rows).toEqual({ n: 5000, ids: 5000, last: 4999, misplaced: 0 });
    const [groups] = await e.rows(`SELECT max(row_group_num_rows)::INTEGER AS most FROM parquet_metadata('${file}')`);
    expect(groups).toEqual({ most: 2048 });
  });
});
