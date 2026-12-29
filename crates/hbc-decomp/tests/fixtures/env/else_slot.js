// ajv's `if` keyword: a helper given "else" is inlined with its callback, so the
// block holds the string, next to a variable of the same name.
const out = [];
const gen = { if: (c, f, g) => { if (c) f(); else if (g) g(); } };
function known(s, what) { return s.level > what; }
function run(cxt) {
  const { gen, it } = cxt;
  const then = it.then;
  const hasThen = then !== undefined && !known(it, then);
  const els = it.else;
  const hasElse = els !== undefined && !known(it, els);
  if (!hasThen && !hasElse) return "none";
  function branch(keyword, clause) {
    return () => {
      const got = cxt.sub({ keyword });
      if (clause) out.push(clause + ":" + keyword + got);
      else cxt.params({ ifClause: keyword });
    };
  }
  if (hasThen && hasElse) {
    const c = cxt.make("ifClause");
    gen.if(it.ok, branch("then", c), branch("else", c));
  } else if (hasThen) {
    gen.if(it.ok, branch("then"));
  } else {
    gen.if(!it.ok, branch("else"));
  }
  return out.splice(0).join(",") + (els === undefined ? "" : "/" + els);
}
const cxt = (it) => ({ it, gen, sub: (o) => "<" + o.keyword + ">", params: (p) => out.push("p " + p.ifClause), make: (n) => n });
print(run(cxt({ level: 1, ok: true })));
print(run(cxt({ level: 1, ok: true, then: 2, else: 3 })));
print(run(cxt({ level: 1, ok: false, then: 2, else: 3 })));
print(run(cxt({ level: 1, ok: false, else: 3 })));
print(run(cxt({ level: 1, ok: true, then: 3 })));
