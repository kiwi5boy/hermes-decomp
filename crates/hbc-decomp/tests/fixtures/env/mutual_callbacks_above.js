// versions: 98 99
// regenerator's async iterator (CoachRX module 177): `invoke` settles a promise with callbacks
// that run it again. hermesc inlines it into its caller and into each callback, so the
// callbacks create each other, all reading what is above `invoke` (`generator`, `Impl`).
(function (global) {
  var has = Object.prototype.hasOwnProperty;
  function tryCatch(fn, obj, arg) {
    try { return { type: "normal", arg: fn.call(obj, arg) }; }
    catch (err) { return { type: "throw", arg: err }; }
  }
  function AsyncIterator(generator, Impl) {
    function invoke(method, arg, resolve, reject) {
      var record = tryCatch(generator[method], generator, arg);
      if (record.type === "throw") { reject(record.arg); }
      else {
        var result = record.arg;
        var value = result.value;
        if (value && typeof value === "object" && has.call(value, "__await")) {
          return Impl.resolve(value.__await).then(function (v) { invoke("next", v, resolve, reject); },
            function (e) { invoke("throw", e, resolve, reject); });
        }
        return Impl.resolve(value).then(function (v) { result.value = v; resolve(result); },
          function (e) { return invoke("throw", e, resolve, reject); });
      }
    }
    var previous;
    this._invoke = function (method, arg) {
      function call() { return new Impl(function (resolve, reject) { invoke(method, arg, resolve, reject); }); }
      return (previous = previous ? previous.then(call, call) : call());
    };
  }
  // Settles at once, so the order is plain.
  function Now(run) {
    var self = this; self.on = [];
    function settle(ok) { return function (v) { self.ok = ok; self.v = v; self.done = true; self.on.forEach(function (f) { f(); }); }; }
    run(settle(true), settle(false));
  }
  Now.prototype.then = function (yes, no) {
    var self = this;
    return new Now(function (resolve, reject) {
      function go() { try { resolve((self.ok ? yes : no)(self.v)); } catch (e) { reject(e); } }
      if (self.done) go(); else self.on.push(go);
    });
  };
  Now.resolve = function (v) {
    return new Now(function (resolve, reject) { if (v === "bad") reject("refused"); else resolve(v); });
  };
  function steps(name, list) {
    var i = 0;
    return {
      next: function (v) { print(name, "next", v); if (i >= list.length) return { value: undefined, done: true }; return { value: list[i++], done: false }; },
      throw: function (e) { print(name, "throw", e); if (i >= list.length) throw "over " + e; return { value: list[i++], done: false }; }
    };
  }
  global.AsyncIterator = AsyncIterator;
  function show(name) { return [function (r) { print(name, "got", r.value, r.done); }, function (e) { print(name, "failed", e); }]; }
  var a = new AsyncIterator(steps("a", [{ __await: 1 }, { __await: "bad" }, { __await: 2 }, "x", "bad", "y"]), Now);
  var b = new AsyncIterator(steps("b", [{ __await: "bad" }, "bad"]), Now);
  [a, b, a, b, a].forEach(function (it, n) {
    var s = show(n);
    it._invoke("next", "arg" + n).then(s[0], s[1]);
  });
})(typeof globalThis !== "undefined" ? globalThis : this);
