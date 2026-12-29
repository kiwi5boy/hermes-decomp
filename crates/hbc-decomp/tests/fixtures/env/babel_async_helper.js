// Babel's `_asyncToGenerator` over a generator (v96 has no `async`): what it is
// given prints as an `async` function, which the helper cannot step. A generator
// it is not given, and one something else sees too, stay generators.
(function () {
  function step(gen, resolve, reject, next, thrower, key, arg) {
    try {
      var info = gen[key](arg);
      var value = info.value;
    } catch (error) {
      reject(error);
      return;
    }
    if (info.done) resolve(value);
    else Promise.resolve(value).then(next, thrower);
  }
  function _asyncToGenerator(fn) {
    return function () {
      var self = this, args = arguments;
      return new Promise(function (resolve, reject) {
        var gen = fn.apply(self, args);
        function next(value) { step(gen, resolve, reject, next, thrower, "next", value); }
        function thrower(err) { step(gen, resolve, reject, next, thrower, "throw", err); }
        next(undefined);
      });
    };
  }
  var log = [];
  function wait(v) { return Promise.resolve(v); }
  function wrap(fn) { log.push("w"); return fn; }
  // Bound once, called through a function of its own.
  var pick = wrap((function () {
    var _ref = _asyncToGenerator(function* (id) {
      log.push("p" + (yield wait(id)));
      return this.k + id;
    });
    return function (_x) { return _ref.apply(this, arguments); };
  })());
  // Handed on at once.
  var direct = wrap(_asyncToGenerator(function* (a) {
    try {
      yield wait(a);
      throw new Error("e" + a);
    } catch (e) {
      log.push(e.message);
    }
  }));
  // Replaced by its first call.
  function send(_x2) { return _send.apply(this, arguments); }
  function _send() {
    _send = _asyncToGenerator(function* (m) { log.push(yield wait(m.k)); });
    return _send.apply(this, arguments);
  }
  // Generators.
  function* count(n) { for (var i = 0; i < n; i++) yield i; }
  var both = function* () { yield 7; };
  var made = _asyncToGenerator(both);
  function finish() {
    for (var x of count(2)) log.push(x);
    for (var y of both()) log.push(y);
    print(log.join(","));
  }
  pick.call({ k: "K" }, 2)
    .then(function (v) { log.push(v); return direct(3); })
    .then(function () { return send({ k: "s" }); })
    .then(function () { return made(); })
    .then(finish, function (e) { print("threw", e); });
})();
