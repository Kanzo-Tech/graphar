/**
 * A native DuckDB connection as an `Engine`, the way a host adapts its own: a file a statement writes
 * is on the disk, relative to the working directory, where `copyFileToBuffer` reads it.
 */

import { readFile, rm } from 'node:fs/promises';

import { DuckDBInstance } from '@duckdb/node-api';

import type { Table } from '../src/index.js';
import type { Engine } from '../src/write.js';

export interface TestEngine extends Engine {
  /** Every statement run, in order. */
  readonly statements: string[];
  rows(sql: string): Promise<Record<string, unknown>[]>;
}

export async function engine(): Promise<TestEngine> {
  const db = await DuckDBInstance.create(':memory:');
  const connection = await db.connect();
  const statements: string[] = [];
  const query = async (sql: string, { signal }: { readonly signal: AbortSignal }): Promise<Table> => {
    signal.throwIfAborted();
    statements.push(sql);
    const reader = await connection.runAndReadAll(sql);
    signal.throwIfAborted();
    const columns = reader.getColumnsObjectJS() as Record<string, unknown[]>;
    return {
      numRows: reader.currentRowCount,
      getChild: (name) => (name in columns ? { get: (i: number) => columns[name]![i] } : null),
    };
  };
  return {
    statements,
    query,
    copyFileToBuffer: async (name) => new Uint8Array(await readFile(name)),
    async dropFiles(names) {
      await Promise.all(names.map((n) => rm(n, { force: true })));
    },
    async rows(sql) {
      const reader = await connection.runAndReadAll(sql);
      return reader.getRowObjectsJS() as Record<string, unknown>[];
    },
  };
}
