// versions: 98 99
// `for await` in an async function: `HermesBuiltin.makeAsyncIterator`, hoisted
// into the machine's dispatch.
async function use(list) { let t = 0; for await (const x of list) { if (x === 9) break; print("item", x); t += x; } return t; }
async function plain(list) { let t = 0; for await (const x of list) t += x; return t; }
async function early(list) { for await (const x of list) { if (x > 1) return "early " + x; } return "none"; }
async function skips(list) { const out = []; for await (const x of list) { if (x === 2) continue; out.push(await x * 10); } return out.join(","); }
async function throws(list) { try { for await (const x of list) { if (x === 2) throw "bad " + x; } } catch (e) { return "caught " + e; } }
async function nested(a) { const out = []; for await (const x of a) { for await (const y of [x, x + 1]) { if (y === 3) break; out.push(y); } } return out.join(","); }
async function holds(list) { const fs = []; for await (const x of list) fs.push(() => x); return fs.map((f) => f()).join(","); }
function closing(n) { return { [Symbol.asyncIterator]() { let i = 0; return { next: async () => ({ done: i >= n, value: i++ }), return: async () => { print("closed"); return {}; } }; } }; }
(async () => {
  const p = (x) => Promise.resolve(x);
  print("use", await use([p(1), 2, 9, 4])); print("use", await use(closing(3)));
  print("plain", await plain([p(1), 2])); print("early", await early(closing(4))); print("early", await early([1]));
  print("skips", await skips([1, p(2), 3])); print("throws", await throws(closing(4))); print("throws", await throws([1]));
  print("nested", await nested([1, 2, 3])); print("holds", await holds([1, 2]));
  try { await plain([1, Promise.reject("no")]); } catch (e) { print("rejected", e); }
})();
