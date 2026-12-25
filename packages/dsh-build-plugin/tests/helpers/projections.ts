export function projectionRead<T extends Record<string, unknown>>(values: T, asOfSeq = 0) {
  return {
    asOfSeq, values,
    meta: Object.fromEntries(Object.keys(values).map(key =>
      [key, { registered: true, error: false, seq: asOfSeq }])),
  };
}
