// An async function as Babel prints it for v96, with a parameter that a
// function nested in it reads: the generator's slot for it is a copy of the
// parameter that nothing writes, and its `let` declared the parameter twice.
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
        // Printed as an `async` function, it gives its promise.
        if (gen && gen.then) {
          gen.then(resolve, reject);
          return;
        }
        function next(value) { step(gen, resolve, reject, next, thrower, "next", value); }
        function thrower(err) { step(gen, resolve, reject, next, thrower, "throw", err); }
        next(undefined);
      });
    };
  }
  var log = [];
  var users = [{ id: 1, n: "a" }, { id: 2, n: "b" }];
  function wrap(fn) { log.push("w"); return fn; }
  var pick = wrap((function () {
    var _ref = _asyncToGenerator(function* (id) {
      var found = users.find((item) => item.id === id);
      if (!found) found = null;
      log.push(found ? found.n : "none");
    });
    return function (_x) { return _ref.apply(this, arguments); };
  })());
  function send(_x2) { return _send.apply(this, arguments); }
  function _send() {
    _send = _asyncToGenerator(function* (envelope) {
      var obj = {
        envelope: envelope,
        get: function (arg) {
          var items = arg;
          if (!arg || !items.length) items = ["event"];
          return envelope.k + items[0];
        },
      };
      log.push(obj.get());
      log.push(obj.get(["z"]) + obj.envelope.k);
    });
    return _send.apply(this, arguments);
  }
  globalThis.pick = pick;
  globalThis.send = send;
  pick(2);
  pick(7);
  send({ k: "e" });
  print(log.join(","));
})();
