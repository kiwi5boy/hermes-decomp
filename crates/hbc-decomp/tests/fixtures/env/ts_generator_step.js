// TypeScript's `__generator` inlined into two functions of a module: both create its `verb`
// closures, with `step` made in them, which read the state one scope above the one they are created on (Discord 4790).
(function () {
  var gen = function (thisArg, body) {
    var _ = { label: 0, sent: function () { if (t[0] & 1) throw t[1]; return t[1]; }, trys: [], ops: [] }, f, y, t, g;
    return g = { next: verb(0), "throw": verb(1), "return": verb(2) },
      typeof Symbol === "function" && (g[Symbol.iterator] = function () { return this; }), g;
    function verb(n) { return function (v) {
    function step(op) {
      if (f) throw new TypeError("Generator is already executing.");
      while (_) try {
        if (f = 1, y && (t = op[0] & 2 ? y["return"] : op[0] ? y["throw"] || ((t = y["return"]) && t.call(y), 0) : y.next) && !(t = t.call(y, op[1])).done) return t;
        if (y = 0, t) op = [op[0] & 2, t.value];
        switch (op[0]) {
          case 0: case 1: t = op; break;
          case 4: _.label++; return { value: op[1], done: false };
          case 5: _.label++; y = op[1]; op = [0]; continue;
          case 7: op = _.ops.pop(); _.trys.pop(); continue;
          default:
            if (!(t = _.trys, t = t.length > 0 && t[t.length - 1]) && (op[0] === 6 || op[0] === 2)) { _ = 0; continue; }
            if (op[0] === 3 && (!t || (op[1] > t[0] && op[1] < t[3]))) { _.label = op[1]; break; }
            if (op[0] === 6 && _.label < t[1]) { _.label = t[1]; t = op; break; }
            if (t && _.label < t[2]) { _.label = t[2]; _.ops.push(op); break; }
            if (t[2]) _.ops.pop();
            _.trys.pop(); continue;
        }
        op = body.call(thisArg, _);
      } catch (e) { op = [6, e]; y = 0; } finally { f = t = 0; }
      if (op[0] & 5) throw op[1]; return { value: op[0] ? op[1] : void 0, done: true };
    }
    return step([n, v]); }; }
  };
  globalThis.first = function (a) {
    var n = a;
    return function () {
      return gen(this, function (s) {
        switch (s.label) {
          case 0: return [4, "first " + n];
          case 1: print("sent", s.sent()); n = n + 1; return [2, n];
        }
      });
    };
  };
  globalThis.second = function (a, b) {
    return function () {
      return gen(this, function (s) {
        switch (s.label) {
          case 0: s.trys.push([0, 2, , 3]); return [4, "second " + a];
          case 1: s.sent(); throw new Error("b" + b);
          case 2: print("caught", s.sent().message); return [3, 3];
          case 3: return [2, b];
        }
      });
    };
  };
})();
for (const g of [first(1)(), second(2, 3)(), first(5)()]) {
  let r = g.next();
  while (!r.done) { print(r.value); r = g.next("x"); }
  print("end", r.value);
}
