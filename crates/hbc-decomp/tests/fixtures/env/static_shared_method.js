// versions: 98 99
// lodash's `lt` and `lte` (CoachRX 2366): one factory inlined several times into one
// function, its closures assigned onto a constructor and so printed as static methods. A
// class carries its methods' bodies, and each read the first copy's variable: `lt` and
// `lte` both compared with `gt`.
(function () {
  function relation(compare, name) {
    return function (a, b) {
      if (typeof a !== "string") { a = +a; b = +b; }
      return name + compare(a, b);
    };
  }
  function Wrapper(value) { this.value = value; }
  Wrapper.prototype.get = function () { return this.value; };
  Wrapper.gt = relation(function (a, b) { return a > b; }, "gt:");
  Wrapper.lt = relation(function (a, b) { return a < b; }, "lt:");
  Wrapper.lte = relation(function (a, b) { return a <= b; }, "lte:");
  globalThis.W = Wrapper;
  print(W.gt(1, 2), W.lt(1, 2), W.lte("a", "a"), new W(3).get());
})();
