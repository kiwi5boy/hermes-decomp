// `x !== x` is how code tests for NaN: it stays a test.
function defaultTo(value, other) {
  return value == null || value !== value ? other : value;
}
function pairs(object) {
  var keys = Object.keys(object), n = keys.length;
  while (n--) {
    var key = keys[n], value = object[key];
    keys[n] = [key, value, value === value && !(value != null && typeof value === "object")];
  }
  return keys;
}
function clamp(n, low) {
  n = +n;
  if (n === n) {
    if (low !== undefined) {
      low = +low;
      low = low === low ? low : 0;
      n = n >= low ? n : low;
    }
  }
  return n;
}
function until(next) {
  var x = next();
  while (x !== x) {
    x = next();
  }
  return x;
}
function same(a, b) {
  return a === b || (a !== a && b !== b);
}
print(defaultTo(NaN, 1), defaultTo(null, 2), defaultTo(3, 4));
print(JSON.stringify(pairs({ a: 1, b: {}, c: NaN })));
print(clamp("5", "x"), clamp("q", 1), clamp(1, 3));
var list = [NaN, NaN, 7, 8];
print(until(function () { return list.shift(); }), list.length);
print(same(NaN, NaN), same(1, 1), same(1, NaN));
