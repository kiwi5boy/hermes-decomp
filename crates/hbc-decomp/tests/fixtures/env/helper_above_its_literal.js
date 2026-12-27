// versions: 98 99
// `sum` is inlined at each use, and hermesc makes the function it is given once
// per round of the inner callback. Its one declaration goes above the object
// whose fields call it (Discord's performance trace totals).
globalThis.totals = function (rows, keys) {
  const list = rows.map(function (r) { return { ms: r.ms, model: { calls: r.n, cost: r.c } }; });
  const sum = function (pick) { return list.reduce(function (acc, row) { return acc + pick(row); }, 0); };
  return {
    keys: keys.map(function (k) { return { k: k, n: sum(function (row) { return row[k]; }) }; }),
    ms: sum(function (row) { return row.ms; }),
    model: {
      calls: sum(function (row) { return row.model.calls; }),
      cost: sum(function (row) { return row.model.cost; }),
    },
  };
};
print(JSON.stringify(totals([{ ms: 1, n: 2, c: 3 }, { ms: 10, n: 20, c: 30 }], ["ms"])));
