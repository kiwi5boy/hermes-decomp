// A test whose two outcomes are the same: what it reads still runs a getter or throws.
let seen = [];
const P = { get isTV() { seen.push("isTV"); return true; }, get limit() { seen.push("limit"); return 5; } };
function mount(p) { if (p.d.isTV) {} }
function width(p, w, s) { const { flex } = s; return [w > p.d.limit ? s.flex : s.flex, flex]; }
function late(p) { if (!p.d.isTV) { return; } return; }
function still(p) { if (p.d.isTV) { return 1; } return 1; }
mount({ d: P }); late({ d: P }); still({ d: P });
const r = width({ d: P }, 7, { flex: 1 });
for (const f of [() => mount({}), () => late({}), () => still({}), () => width({}, 1, { flex: 1 })]) {
  try { f(); } catch (e) { seen.push(e instanceof TypeError); }
}
print(r.join(), seen.join());
