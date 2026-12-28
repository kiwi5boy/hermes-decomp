// versions: 98 99
// The default of an async function's parameter that a function inside reads: the
// parameter is a slot then, and the default computed first in a register of its name.
async function plain(x = 2) { const g = () => x; await 0; return g(); }
async function noAwait(x = 2) { const g = () => x; return g(); }
async function inner(x = 2) { const g = async () => await x; return await g(); }
async function two(x = 2, y = x + 1) { const g = async () => (await x) + y; return await g(); }
function log(p) { return p.then((v) => print("ok " + JSON.stringify(v)), (e) => print("no " + e.message)); }
log(plain()).then(() => log(plain(null))).then(() => log(plain(5))).then(() => log(noAwait()))
  .then(() => log(inner())).then(() => log(inner(7))).then(() => log(two())).then(() => log(two(1))).then(() => log(two(1, 9)));
