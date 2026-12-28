// `try`/`finally` whose every way out is a `return` or a jump, and `for...of` loops with a
// global read in them.
function src(n) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { return i < n ? { value: ++i, done: false } : { value: undefined, done: true }; }, return() { print("close"); return {}; } }; }
function boom(x) { if (x === 3) throw "boom"; return x; }
let seen = 1; const peek = () => seen;
const fs = {
  slot_out(n) { let x = n; const g = () => x; try { print("b", g()); if (n === 1) return x; boom(n); x = 5; } finally { x = 0; print("f", g()); } return x; },
  slot_all(n) { let x = n; const g = () => x; try { print("b", g()); if (n === 1) return x; if (n === 2) return [x]; boom(n); return { x }; } finally { x = 9; print("f", g()); } },
  fresh(n) { let x = n; const g = () => x; try { print(g()); if (n === 1) return []; boom(n); return [g()]; } finally { x = 7; } },
  global_val(n) { try { seen = n; if (n === 1) return seen; boom(n); return peek(); } finally { seen = 100; } },
  brk(n) { let out = []; for (const y of [1, 2, 3]) { try { if (y === n) break; if (y === 2) continue; out.push(boom(y)); } finally { out.push("f" + y); } } return out; },
  cont_all(n) { let out = []; for (const y of [1, 2, 3, 4]) { try { if (y === n) continue; if (y === 4) break; boom(y); out.push(y); continue; } catch (e) { out.push(e); continue; } finally { out.push("f" + y); } } return out; },
  lab(n) { let out = []; outer: for (const y of [1, 2]) { for (const z of [1, 2, 3]) { try { if (z === n) continue outer; if (z === 2) break; out.push(y, boom(z)); } finally { out.push("f" + y + z); } } out.push("e" + y); } return out; },
  sw(n) { let out = []; for (const y of [1, 2, 4]) { try { switch (y) { case 1: out.push("one"); break; case 2: if (n === 2) continue; out.push("two"); break; default: if (n === 3) return out; out.push("d"); } out.push("after"); } finally { out.push("f"); } } return out; },
  inner_loop(n) { let out = []; try { while (true) { n++; if (n > 5) break; if (n % 2) continue; out.push(n); } if (n > 6) return []; return out; } finally { out.push("f"); } },
  of_ret(n) { for (const y of src(3)) { try { if (y === n) return y; boom(y); } finally { print("fin", y); } } return "end"; },
  of_glob(n) { const s = src(4); let t = ""; for (const y of s) { if (y === n) break; t += String(y) + globalThis.boom(y === 3 ? 0 : y); } print(s.next().value); return t; },
  of_twice(n) { const s = src(5); let t = []; for (const y of s) { t.push(Math.max(y, n)); if (y === 2) break; } for (const y of s) t.push(Math.min(y, n)); return t; },
  of_step(n) { let t = 0; for (const y of [n, 2, 3]) { for (let i = 0; i < 3; i++) { if (i === y) continue; t += Math.abs(i - y); } } return t; },
  ret_undef(n) { try { if (n === 1) return; boom(n); return undefined; } finally { print("fin"); } },
  two(n) { try { try { if (n === 1) return []; boom(n); return {}; } finally { print("in"); } } finally { print("out"); } },
};
for (const k in fs) for (let n = 0; n < 5; n++) { print("#" + k + n); try { print(JSON.stringify(fs[k](n))); } catch (e) { print("threw", e); } }
