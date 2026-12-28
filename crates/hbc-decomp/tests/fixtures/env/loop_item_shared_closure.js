// The same through `for…of`, `catch` and a nested loop: each turn's closures keep their own value.
globalThis.lib = (function () {
  const out = [], seen = {};
  function keep(id, more) { if (more) out.push(() => { seen[id] = (seen[id] || 0) + 1; return "k" + id; }); out.push(() => id + "=" + seen[id]); }
  return {
    one(id) { keep(id, true); return id; },
    each(list) { for (const x of list) { if (x !== 3) keep(x, x % 2); } },
    nest(o) { for (const k in o) { for (const v of o[k]) keep(k + v, true); keep(k, true); } },
    fail(f) { try { f(); } catch (e) { keep(e, true); } },
    run: () => { const r = out.map((f) => f()).join(" "); out.length = 0; return r; },
  };
})();
lib.one("z"); print(lib.run());
lib.each([1, 2, 3, 5]); print(lib.run());
lib.nest({ a: ["x", "y"], b: ["w"] }); print(lib.run());
lib.fail(() => { throw "boom"; }); print(lib.run());
