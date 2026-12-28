// versions: 96 98 99
// A `for-in` whose object is a global and whose flag is set before each key
// (the package object-keys, over `window`).
globalThis.window = { a: 1, b: {}, location: { bad: 1 } };
globalThis.make = function (test) {
  var has = Object.prototype.hasOwnProperty;
  var equals = function (o) { var c = o.constructor; return c && c.prototype === o; };
  var skip = { $location: true };
  var bug = (function () {
    if (typeof window === 'undefined') { return false; }
    for (var k in window) {
      try {
        if (!skip['$' + k] && has.call(window, k) && window[k] !== null && typeof window[k] === 'object') {
          try { equals(window[k]); } catch (e) { return true; }
        }
      } catch (e) { return true; }
    }
    return false;
  }());
  return function (o) { return bug ? 'bug' : equals(o); };
};
print(globalThis.make()({}));
