function param({ a = 1, b, c = "x", d = {} }) { return [a, b, c, JSON.stringify(d)].join(); }
function body(p) { const { a = 1, b = a + 1, c } = p; return a + b + c; }
function called(p, f) { const { a = f("a"), b = f("b") } = p; return a + b; }
function captured({ a = 1, b = 2 }) { return () => a + b; }
function setAgain({ a = 1 }) { a++; return a; }
function nested({ o: { x = 5 } = {}, y = 6 }) { return x + y; }
function ordered(p) { const log = []; const { a = log.push("da"), b = log.push("db") } = p(log); return log.join(); }
print(param({}), param({ a: 2, b: 3, c: 4, d: { e: 1 } }), param({ a: null }));
print(body({ c: 1 }), body({ a: 5, c: 1 }), called({}, x => x + "!"), called({ a: 1 }, x => x), captured({})(), captured({ a: 5 })());
print(setAgain({}), setAgain({ a: 7 }), nested({}), nested({ o: { x: 1 }, y: 2 }));
print(ordered(log => ({ get a() { log.push("ga"); }, get b() { log.push("gb"); } })));
try { param(); } catch (e) { print(e instanceof TypeError); }
print(param.length, body.length, setAgain.length);
function words(o) { var f = () => async; f(); var { async = 1, get = 2, set = 3 } = o; return [f(), get, set].join(); }
print(words({}), words({ async: 4, get: 5, set: 6 }));
