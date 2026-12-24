/** The small part of SQLite that the store uses. Node and Cloudflare each have their own version of it. */
export type Value = string | number | null
export type Row = Record<string, unknown>

export interface Statement {
  run(...values: Value[] | [Record<string, Value>]): void
  get(...values: Value[] | [Record<string, Value>]): Row | undefined
  all(...values: Value[] | [Record<string, Value>]): Row[]
}

export interface Db {
  exec(sql: string): void
  prepare(sql: string): Statement
  /** Runs all writes in `work`, or none of them when it throws. */
  transaction(work: () => void): void
  close(): void
}
