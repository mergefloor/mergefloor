/** The store in the SQLite database of a Durable Object. */
import type { Db, Row, Value } from '../src/db.ts'

export function createDurableDb(storage: DurableObjectStorage): Db & { rowsWritten(): number } {
  let written = 0
  const execute = (sql: string, values: Value[]): Row[] => {
    const cursor = storage.sql.exec(sql, ...values)
    const rows = cursor.toArray() as Row[]
    written += cursor.rowsWritten
    return rows
  }
  return {
    rowsWritten: () => written,
    exec: (sql) => void execute(sql, []),
    prepare(sql) {
      // A Durable Object takes values by position only, so `:name` and `?1` become `?`.
      const order: (string | number)[] = []
      const text = sql.replace(/:([a-zA-Z]\w*)|\?(\d+)/g, (_, name?: string, position?: string) => {
        order.push(name ?? Number(position))
        return '?'
      })
      const list = (given: Value[] | [Record<string, Value>]): Value[] => {
        if (order.length === 0) return given as Value[]
        const named = given[0] as Record<string, Value>
        return order.map((key) => (typeof key === 'number' ? (given as Value[])[key - 1] : named[key]))
      }
      return {
        run: (...given) => void execute(text, list(given)),
        get: (...given) => execute(text, list(given))[0],
        all: (...given) => execute(text, list(given)),
      }
    },
    transaction: (work) => storage.transactionSync(work),
    close() {},
  }
}
