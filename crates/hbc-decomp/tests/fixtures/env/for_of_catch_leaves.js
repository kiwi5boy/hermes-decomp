// A `catch` of the source's in a `for...of` that breaks, returns or goes on: the compiler's own
// catch, which closes the iterator, is another one.
function src(n) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { return i < n ? { value: ++i, done: false } : { value: undefined, done: true }; }, return() { print("close"); return {}; } }; }
function boom(x) { if (x === 3) throw "boom"; return x; }
const fs = {
  brk(n) { for (const y of src(4)) { try { boom(y); } catch (e) { print("c", e); break; } print(y); } return "end"; },
  ret(n) { for (const y of src(4)) { try { boom(y); print(y); } catch (e) { print("c", e); return "r"; } } return "end"; },
  cont(n) { for (const y of src(5)) { try { if (y === 5) break; boom(y); print(y); } catch (e) { print("c", e); } } return "end"; },
  cont2(n) { let t = 0; for (const y of src(5)) { try { boom(y); if (y > n) return t; t += y; } catch (e) { t += 100; continue; } finally { t += 1000; } } return t; },
  thr(n) { for (const y of src(4)) { try { boom(y); print(y); } catch (e) { print("c", e); throw "other"; } } return "end"; },
  dstr(n) { for (const y of src(4)) { try { const [a, b = boom(y)] = [y]; print(a, b); } catch (e) { print("c", e); break; } } return "end"; },
  inner(n) { try { boom(3); } catch (e) { for (const y of src(4)) { if (y === 2) break; print(e, y); } } return "end"; },
  inner2(n) { try { boom(3); } catch (e) { const [a] = src(4); print(e, a); } return "end"; },
  asgn(n) { let a, b; try { [a, b] = src(1); boom(3); } catch (e) { print("c", e, a, b); [b] = src(2); } return [a, b]; },
  gen: function (n) { return [...(function* () { for (const y of src(4)) { try { yield boom(y); } catch (e) { yield "c" + e; break; } } })()]; },
};
for (const k in fs) for (let n = 1; n < 4; n++) { print("#" + k + n); try { print(JSON.stringify(fs[k](n))); } catch (e) { print("threw", e); } }
