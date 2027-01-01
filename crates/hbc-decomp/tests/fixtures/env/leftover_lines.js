// A `new` whose prototype read is the compiler's own, and `for...in` loops whose header
// copies a variable: over an object, over nothing at all, and with a first value that differs.
function Box(a, b) {
  this.a = a;
  this.b = b;
  if (arguments.length > 2) return { a: "other", b: b };
}
Box.prototype.sum = function () { return this.a + this.b; };
function make(a) {
  if (a < 0) throw new RangeError("below " + a);
  var b = new Box(a, new Box(a, 1).sum());
  var p = Box.prototype;
  return [b.sum(), p === Object.getPrototypeOf(b), new Box(1, 2, 3).a].join();
}
function all(o, f) {
  var r = true;
  for (var k in o) r = f(o[k]) && r;
  return r;
}
function last(o) {
  var k;
  for (k in o) o[k] = o[k] + 1;
  return k;
}
function count(o, from) {
  var n = from, seen = "none";
  for (var k in o) {
    if (k === "skip") continue;
    n = n + 1;
    seen = k;
  }
  return n + seen;
}
function odd(v) { return v % 2 === 1; }
print(make(2));
try { make(-1); } catch (e) { print(e instanceof RangeError, e.message); }
print(all({ a: 1, b: 3 }, odd), all({ a: 1, b: 2 }, odd), all(null, odd), all(undefined, odd));
print(last({ x: 1, y: 2 }), last(null), last({}));
print(count({ a: 1, skip: 2, b: 3 }, 5), count(null, 7), count({}, 9));
