// versions: 98 99
// A `for-in` in a generator and in an async function: hermesc keeps the state of the
// enumeration in environment slots.
globalThis.pairs = function* (o, tag) {
  if (o !== null && typeof o === 'object') {
    for (const k in o) {
      const v = o[k];
      yield [k, tag];
      yield [k, v];
    }
  }
};
globalThis.merge = async function (into, from, wait) {
  let changed = await wait;
  const seen = Object.keys(from).length;
  for (const k in from) {
    const c = into[k];
    if (c != null && c.on != null) {
      into[k] = { on: true, was: c.on };
      changed = true;
    }
  }
  if (changed) { await wait; }
  return [changed, seen];
};
print(JSON.stringify([...globalThis.pairs({ a: 1, b: 2 }, 't')]));
print(JSON.stringify([...globalThis.pairs(null, 't')]));
const into = { a: { on: 0 }, b: {}, c: null };
globalThis.merge(into, { a: 1, b: 1, c: 1 }, false).then((r) => print(JSON.stringify([r, into])));
