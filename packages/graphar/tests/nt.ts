/**
 * Triples as lines, to compare: a term as N-Triples writes it, a simple literal bare. The same
 * line from an RDF/JS quad and from a row of `Rdf.match`'s SQL, so a reading is compared with the
 * triples it was written from and with the oracle's `expected.nt`.
 */

import type { Quad, Term } from '@rdfjs/types';

import { TRIPLE_COLUMNS } from '../src/rdf.js';
import type { TestEngine } from './engine.js';

const XSD_STRING = 'http://www.w3.org/2001/XMLSchema#string';

const literal = (value: string, datatype: string, language: string): string =>
  `${JSON.stringify(value)}${language !== '' ? `@${language}` : datatype === XSD_STRING ? '' : `^^<${datatype}>`}`;

const term = (t: Term): string => {
  if (t.termType === 'NamedNode') return `<${t.value}>`;
  if (t.termType === 'BlankNode') return `_:${t.value}`;
  if (t.termType === 'Literal') return literal(t.value, t.datatype.value, t.language);
  throw new Error(`a ${t.termType}`);
};

/** A quad's line. */
export const line = (q: Quad): string => `${term(q.subject)} ${term(q.predicate)} ${term(q.object)}`;

/** The lines of the triples `sql` answers on `e`: a row of {@link TRIPLE_COLUMNS} each, sorted. */
export async function lines(e: TestEngine, sql: string): Promise<string[]> {
  return (await e.rows(sql))
    .map((row) => {
      const [s, p, o, t, d, l] = TRIPLE_COLUMNS.map((c) => (row[c] === null ? '' : String(row[c])));
      const subject = s!.startsWith('_:') ? s! : `<${s}>`;
      const object = t === 'IRI' ? `<${o}>` : t === 'BlankNode' ? o! : literal(o!, d!, l!);
      return `${subject} <${p}> ${object}`;
    })
    .sort();
}
