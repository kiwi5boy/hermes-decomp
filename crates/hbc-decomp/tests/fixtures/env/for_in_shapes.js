// for-in loops hermesc lowers in shapes the decompiler once left as
// `__forInKeys(o)`: inside a `switch` case, an inlined `for (k in o) return
// true` (only the first key is ever taken), and a loop whose exit is code of
// its own (both `JmpUndefined`s go to it).
function hasAny(o) { for (var k in o) return true; return false; }
function props(tag, config, defaults) {
  var out = {};
  switch (tag) {
    case 1:
      for (var key in config) {
        if (key !== "ref") out[key] = config[key];
      }
      break;
    case 2:
      for (var d in defaults) {
        if (out[d] === undefined) out[d] = defaults[d];
      }
      break;
  }
  return out;
}
var pending = {};
function clear(t, key) {
  if (!hasAny(pending)) delete t[key];
  return t;
}
var ordering = ["a", "b"];
function valid(m) {
  for (var key in m) {
    if (ordering.indexOf(key) === -1) return false;
  }
  var n = 0;
  for (var i = 0; i < ordering.length; ++i) if (m[ordering[i]]) n++;
  return n > 0;
}
function Duration(m) { this.ok = valid(m); }
print(JSON.stringify(props(1, { a: 1, ref: 2 }, null)), JSON.stringify(props(2, null, { b: 3 })));
print(JSON.stringify(clear({ a: 1, b: 2 }, "a")));
pending.x = 1;
print(JSON.stringify(clear({ a: 1 }, "a")), hasAny({}), hasAny(null), hasAny({ q: 1 }));
print(new Duration({ a: 1 }).ok, new Duration({ c: 1 }).ok, new Duration({}).ok);
