/**
 * Triples as lines, to compare: a term as N-Triples writes it, a simple literal bare. The same
 * line from an RDF/JS quad and from a row of `Rdf.match`'s SQL, so a reading is compared with the
 * triples it was written from and with the oracle's `expected.nt`.
 */

import type { Quad, Term } from '@rdfjs/types';

import { TRIPLE_COLUMNS } from '../src/rdf.js';
import type { TestEngine } from './engine.js';

const XSD_STRING = 'http://www.w3.org/2001/XMLSchema#string';

const XSD_DOUBLE = 'http://www.w3.org/2001/XMLSchema#double';

/**
 * A double's canonical form (XML Schema 1.1 Part 2 §3.3.5.2): the view writes the engine's text of
 * a number (`1.8`), the oracle and the data the canonical (`1.8E0`) or any other (`1.80`), and RDF
 * 1.1 Concepts §3.3 makes them one literal — so lines compare up to it, as the round trip promises.
 */
function canonicalDouble(text: string): string {
  const v = text === 'INF' || text === '+INF' ? Infinity : text === '-INF' ? -Infinity : Number(text);
  if (Number.isNaN(v)) return 'NaN';
  if (!Number.isFinite(v)) return v > 0 ? 'INF' : '-INF';
  if (v === 0) return Object.is(v, -0) ? '-0.0E0' : '0.0E0';
  const [mantissa, exponent] = v.toExponential().split('e') as [string, string];
  return `${mantissa.includes('.') ? mantissa : `${mantissa}.0`}E${Number(exponent)}`;
}

const XSD_DATE_TIME_STAMP = 'http://www.w3.org/2001/XMLSchema#dateTimeStamp';

/**
 * A date-time's canonical form in UTC (XML Schema 1.1 Part 2 §3.3.7.2): a `timestamp` holds the
 * instant, so `10:00:00.250+02:00` reads back `08:00:00.25Z`, as the round trip promises.
 */
function canonicalDateTime(text: string): string {
  const [whole, fraction = ''] = new Date(text).toISOString().slice(0, -1).split('.') as [string, string?];
  const kept = fraction.replace(/0+$/, '');
  return `${whole}${kept === '' ? '' : `.${kept}`}Z`;
}

const canonical = (value: string, datatype: string): string =>
  datatype === XSD_DOUBLE ? canonicalDouble(value) : datatype === XSD_DATE_TIME_STAMP ? canonicalDateTime(value) : value;

const literal = (value: string, datatype: string, language: string): string =>
  `${JSON.stringify(canonical(value, datatype))}${language !== '' ? `@${language}` : datatype === XSD_STRING ? '' : `^^<${datatype}>`}`;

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
