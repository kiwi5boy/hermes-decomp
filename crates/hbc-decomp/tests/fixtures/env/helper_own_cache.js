// A factory's closure, made once at the top of a module and called from its functions: hermesc
// inlines the call, which reads the factory's variables through the closure's environment. The
// text must read that variable, not one the calling function declares.
function load() {
  function decoder(prefix) {
    let text = "";
    const push = (s) => { text += prefix + s; };
    return (s) => { for (let i = 0; i < s.length; i++) push(s[i]); const r = text; text = ""; return r; };
  }
  function cached(name, make) {
    let p = null, gen = 0;
    function ensure() {
      if (!p) { const g = gen; p = make().then((v) => { if (g === gen) print("set", name, v); }).catch(() => { if (g === gen) p = null; }); }
      return p;
    }
    return { ensure, reset: () => { gen++; p = null; } };
  }
  const html = decoder("h"), xml = decoder("x");
  let n = 0;
  const one = cached("one", () => Promise.resolve(++n)), two = cached("two", () => Promise.resolve(n += 10));
  function sub(cb) { let done = false; two.ensure().then(() => { if (!done) cb(); }); return () => { done = true; }; }
  function sub1(cb) { let done = false; one.ensure().then(() => { if (!done) cb(); }); return () => { done = true; }; }
  return { html: (s) => html(s), xml: (s) => xml(s), sub, sub1, reset: () => { one.reset(); two.reset(); }, count: () => n };
}
const m = load();
print(m.html("ab"), m.xml("cd"), m.html("e"));
m.sub(() => print("a")); m.sub(() => print("b")); m.sub1(() => print("c")); m.sub1(() => print("d"));
print(m.count()); m.reset(); m.sub(() => print("e")); print(m.count());
