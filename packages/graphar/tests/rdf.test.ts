/**
 * `conformance/rdf`, the graphs `graphar-rdf`'s example writes from
 * `crates/graphar-rdf/tests/data/people.ttl` and each of its three shape documents, attached to a
 * native DuckDB and read back as RDF, and compared with the `expected.nt` beside each: the triples
 * graphar-rdf's oracle reads from the same files, with no SQL in the way.
 */

import { cp, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve as resolvePath } from 'node:path';

import { DataFactory, Parser } from 'n3';
import { afterAll, describe, expect, it } from 'vitest';

import { attach, GraphArError, isNumeric, isTemporal, type Property, type Resolve } from '../src/index.js';
import { rdf, type Rdf, type TriplePattern } from '../src/rdf.js';
import { engine, type TestEngine } from './engine.js';
import { line, lines } from './nt.js';

const RDF = resolvePath(import.meta.dirname, '../../../conformance/rdf');
const DATA = resolvePath(import.meta.dirname, '../../../crates/graphar-rdf/tests/data');
const SAMPLE = resolvePath(import.meta.dirname, '../../../conformance/sample');
const under = (dir: string): Resolve => (paths) => paths.map((p) => `${dir}/${p}`);
const entry = 'graph.graph.yml';
const XSD = 'http://www.w3.org/2001/XMLSchema#';

const temporary: string[] = [];
afterAll(() => Promise.all(temporary.map((d) => rm(d, { recursive: true, force: true }))));

/** A copy of a graph, with `edit` applied to one of its files, or the file removed. */
async function copy(from: string, file: string, edit: ((text: string) => string) | null): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), 'graphar-rdf-'));
  temporary.push(dir);
  await cp(from, dir, { recursive: true });
  if (edit === null) await rm(join(dir, file));
  else await writeFile(join(dir, file), edit(await readFile(join(dir, file), 'utf8')));
  return dir;
}


/** The oracle's triples of the graph in `dir`: its `expected.nt`. */
const expectedOf = async (dir: string): Promise<string[]> =>
  new Parser({ format: 'N-Triples' }).parse(await readFile(join(dir, 'expected.nt'), 'utf8')).map(line).sort();

const all = (e: TestEngine, r: Rdf, pattern?: TriplePattern): Promise<string[]> => lines(e, r.match(pattern).sql);

describe.each([
  ['shacl', 'people.shacl.ttl'],
  ['shexj', 'people.shex.json'],
  ['shexc', 'people.shex'],
] as const)('attach over the graph written with %s', async (syntax, source) => {
  const e = await engine();
  const g = await attach(e, `rdf_${syntax}`, under(join(RDF, syntax)), { entry });
  const r = (await rdf(g))!;

  it('reads exactly the triples the oracle reads', async () => {
    const expected = await expectedOf(join(RDF, syntax));
    const got = await all(e, r);
    expect(got).toEqual(expected);
    expect(new Set(got).size).toBe(got.length);
  });

  it('keeps the shape document and the mapping exactly as they were saved', async () => {
    expect(r.shapes).toEqual({ syntax, text: await readFile(join(DATA, source), 'utf8') });
    expect(r.mapping).toBe(await readFile(join(RDF, syntax, 'mapping.ttl'), 'utf8'));
  });

  it('reads a triple pattern from only the maps that can make it', async () => {
    const { namedNode, literal } = DataFactory;
    const ex = (p: string) => namedNode(`https://example.org/${p}`);
    const every = await all(e, r);
    const patterns: [TriplePattern, (l: string) => boolean][] = [
      [{ subject: ex('alice') }, (l) => l.startsWith('<https://example.org/alice> ')],
      [{ predicate: namedNode('http://xmlns.com/foaf/0.1/name') }, (l) => l.includes(' <http://xmlns.com/foaf/0.1/name> ')],
      [{ predicate: ex('knows'), object: ex('alice') }, (l) => l.endsWith(' <https://example.org/knows> <https://example.org/alice>')],
      [
        { predicate: namedNode('http://www.w3.org/1999/02/22-rdf-syntax-ns#type'), object: ex('Organization') },
        (l) => l.endsWith(' <https://example.org/Organization>'),
      ],
      [{ object: literal('31', namedNode(`${XSD}integer`)) }, (l) => l.endsWith(` "31"^^<${XSD}integer>`)],
      [{ object: literal('Alice') }, (l) => l.endsWith(' "Alice"')],
      // A double is matched by its value: bob's `1.80`, stored as a number, is `1.8E0` too.
      [{ object: literal('1.8E0', namedNode(`${XSD}double`)) }, (l) => l.endsWith(` "1.8E0"^^<${XSD}double>`)],
      // An instant is matched by its value: bob's `10:00:00.250+02:00` is `08:00:00.25Z`.
      [{ object: literal('2021-06-15T08:00:00.25Z', namedNode(`${XSD}dateTimeStamp`)) }, (l) => l.endsWith(` "2021-06-15T08:00:00.25Z"^^<${XSD}dateTimeStamp>`)],
      // A year is its lexical form: dave's `0999`, and no `999`.
      [{ object: literal('0999', namedNode(`${XSD}gYear`)) }, (l) => l.endsWith(` "0999"^^<${XSD}gYear>`)],
      [{ object: literal('999', namedNode(`${XSD}gYear`)) }, () => false],
      [{ predicate: ex('nothing') }, () => false],
    ];
    for (const [pattern, keep] of patterns) {
      const expected = every.filter(keep);
      expect(await all(e, r, pattern)).toEqual(expected);
    }
    expect(every.filter((l) => l.endsWith(' "Alice"'))).toHaveLength(1);
    // A predicate only one edge type has reads only that edge type's relation.
    const { sql } = r.match({ predicate: ex('knows') });
    const body = sql.slice(sql.indexOf(') SELECT ') + 2);
    expect(body).toContain('"Person_knows_Person"');
    expect(body).not.toContain('"Organization"');
  });

  it('says what the mapping says of every type, property and edge type', () => {
    expect(r.vertexTypes.map((v) => [v.type, v.iri, v.shape])).toEqual([
      ['Organization', 'https://example.org/Organization', 'https://example.org/shapes/Organization'],
      ['Person', 'https://example.org/Person', 'https://example.org/shapes/Person'],
    ]);
    const person = r.vertexTypes.find((v) => v.type === 'Person')!;
    const p = (name: string) => {
      const { iri, termType, datatype, language } = person.properties.find((x) => x.name === name)!;
      return { iri, termType, datatype, ...(language === undefined ? {} : { language }) };
    };
    expect(p('subject')).toEqual({ iri: undefined, termType: 'IRI', datatype: undefined });
    expect(p('name')).toEqual({ iri: 'http://xmlns.com/foaf/0.1/name', termType: 'Literal', datatype: `${XSD}string` });
    expect(p('name_2')).toEqual({ iri: 'https://schema.org/name', termType: 'Literal', datatype: `${XSD}string` });
    expect(p('age')).toEqual({ iri: 'https://example.org/age', termType: 'Literal', datatype: `${XSD}integer` });
    expect(p('graduated')).toEqual({ iri: 'https://example.org/graduated', termType: 'Literal', datatype: `${XSD}gYear` });
    // A year is a `string` in GraphAr's words, GraphAr having no year, and a number in the reading's
    // table, because the mapping says it is a year.
    expect(g.vertexTypes.find((v) => v.type === 'Person')!.properties.find((x) => x.name === 'graduated')!.dataType).toBe('string');
    const graduated = person.properties.find((x) => x.name === 'graduated')!;
    expect([graduated.dataType, graduated.type, graduated.stats?.min, graduated.stats?.max]).toEqual(['int64', 'BIGINT', undefined, undefined]);
    // Each family by its guard.
    const by = (guard: (p: Property) => boolean) => person.properties.filter(guard).map((x) => x.name).sort();
    expect(by(isTemporal)).toEqual(['born', 'joined']);
    expect(by(isNumeric)).toEqual(['age', 'graduated', 'height']);
    expect(p('homepage')).toEqual({ iri: 'https://example.org/homepage', termType: 'IRI', datatype: undefined });
    // A tagged string is a column per language, the tag the mapping's: a set has its own triples
    // map, matched by its name, and a single one is its type's.
    const LANG_STRING = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#langString';
    for (const language of ['en', 'es']) {
      expect(p(`nick_${language}`)).toEqual({ iri: 'https://example.org/nick', termType: 'Literal', datatype: LANG_STRING, language });
    }
    expect(p('tag')).toEqual({ iri: 'https://example.org/tag', termType: 'Literal', datatype: `${XSD}string` });
    expect(p('motto_en')).toEqual({ iri: 'https://example.org/motto', termType: 'Literal', datatype: LANG_STRING, language: 'en' });
    expect(r.edgeTypes.map((t) => [t.name, t.iri])).toEqual([
      ['Person_knows_Person', 'https://example.org/knows'],
      ['Person_worksFor_Organization', 'https://example.org/worksFor'],
    ]);
  });

  it('reads a year as its number in the table, and as its lexical form in a triple', async () => {
    const person = r.vertexTypes.find((v) => v.type === 'Person')!;
    const raw = g.vertexTypes.find((v) => v.type === 'Person')!;
    const years = await e.rows(`SELECT graduated FROM ${person.table} ORDER BY ${person.index}`);
    const texts = await e.rows(`SELECT graduated FROM ${raw.table} ORDER BY ${raw.index}`);
    expect(years.map((y) => (y.graduated === null ? null : Number(y.graduated)))).toEqual(
      texts.map((t) => (t.graduated === null ? null : Number(/^-?\d+/.exec(String(t.graduated))![0]))),
    );
    expect(texts.map((t) => t.graduated)).toContain('0999');
    // A brush is a comparison of numbers, with no cast in it.
    const brushed = await e.rows(`SELECT count(*)::INTEGER AS n FROM ${person.table} WHERE graduated BETWEEN 990 AND 1000`);
    expect(brushed[0]?.n).toBe(1);
  });

  it('refuses a year that is not one when it is read, naming the column and the value', async () => {
    const person = g.vertexTypes.find((v) => v.type === 'Person')!;
    const forged = {
      ...g,
      vertexTypes: g.vertexTypes.map((v) => (v === person ? { ...v, table: `(SELECT * REPLACE ('16x' AS graduated) FROM ${v.table})` } : v)),
    };
    const table = (await rdf(forged))!.vertexTypes.find((v) => v.type === 'Person')!.table;
    await expect(e.rows(`SELECT graduated FROM ${table}`)).rejects.toThrow('`Person`.`graduated` is an xsd:gYear and holds 16x, which is no year');
  });

  it('labels what the shapes label, and nothing else', () => {
    const person = r.vertexTypes.find((v) => v.type === 'Person')!;
    const organization = r.vertexTypes.find((v) => v.type === 'Organization')!;
    const knows = r.edgeTypes.find((t) => t.edgeType === 'knows')!;
    const label = (name: string) => {
      const { label, description } = person.properties.find((x) => x.name === name)!;
      return { label, description };
    };
    if (syntax === 'shexc') {
      // No ShExC parser here: a ShExC document gives no labels.
      expect([person.label, label('name').label, knows.label]).toEqual([undefined, undefined, undefined]);
      return;
    }
    // The untagged one, else `en`.
    expect([person.label, person.description]).toEqual(['Person', 'Someone the graph knows of.']);
    expect(label('name')).toEqual({ label: 'name', description: 'What the person is called.' });
    expect(label('nick_en')).toEqual({ label: 'nickname', description: undefined });
    expect(label('age')).toEqual({ label: undefined, description: undefined });
    expect(knows.label).toBe('knows');
    expect([organization.label, organization.description]).toEqual([undefined, undefined]);
  });

  it('is still the Graph attach answers for any graph', async () => {
    expect((await e.rows(g.vertex('Person', 0).sql))[0]).toMatchObject({ subject: 'https://example.org/alice', name: 'Alice' });
    expect(g.vertexTypes.map((v) => v.count)).toEqual([1, 4]);
  });
});

describe('rdf and the mapping', async () => {
  const e = await engine();

  it('reads no RDF where the graph document names no mapping', async () => {
    await using sample = await attach(e, 'sample', under(SAMPLE), { entry: 'sample.graph.yml' });
    expect(await rdf(sample)).toBeNull();
  });

  it('refuses a mapping the graph document names and that does not read, and the graph stays attached as GraphAr', async () => {
    const dir = await copy(join(RDF, 'shacl'), 'mapping.ttl', null);
    await using g = await attach(e, 'none', under(dir), { entry });
    const err = await rdf(g).catch((x: unknown) => x);
    expect(err).toBeInstanceOf(GraphArError);
    expect((err as GraphArError).code).toBe('unreadable');
    expect((await e.rows(g.vertex('Person', 0).sql))[0]).toMatchObject({ name: 'Alice' });
  });

  it.each([
    ['a graph map', (t: string) => t.replace('_:b2 rml:reference "subject" ;', '_:b2 rml:reference "subject" ; rml:graphMap [ rml:constant <urn:g> ] ;'), 'unsupported'],
    ['a template', (t: string) => t.replace('rml:reference "founded"', 'rml:template "{founded}"'), 'unsupported'],
    ['a triple outside the maps', (t: string) => `${t}\n<urn:a> <urn:b> <urn:c> .\n`, 'unsupported'],
    ['a map of no type', (t: string) => t.replace('<#Person/tag>', '<#Nothing/tag>'), 'invalid'],
    ['Turtle that is not', (t: string) => `${t} <`, 'unparseable'],
  ])('a mapping with %s', async (_, edit, code) => {
    // Each edit changes the mapping: one that matched nothing would test the mapping as written.
    const dir = await copy(join(RDF, 'shacl'), 'mapping.ttl', (t) => {
      const edited = edit(t);
      expect(edited).not.toBe(t);
      return edited;
    });
    await using g = await attach(e, 'refused', under(dir), { entry });
    const err = await rdf(g).catch((x: unknown) => x);
    expect(err).toBeInstanceOf(GraphArError);
    expect((err as GraphArError).code).toBe(code);
  });
});
