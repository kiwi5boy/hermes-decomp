// Babel's `async` functions keep their parameters on the `function*` inside a
// wrapper that has none. A default in one is counted from the former.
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
  var log = [], hits = 0;
  function wait(v) { return Promise.resolve(v); }
  function make() { return ++hits; }
  function send(_x, _x2) { return _send.apply(this, arguments); }
  function _send() {
    _send = _asyncToGenerator(function* (a, b) {
      var flag = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : false;
      var n = arguments.length > 3 && arguments[3] !== undefined ? arguments[3] : 7;
      log.push([a, yield wait(b), flag, n]);
    });
    return _send.apply(this, arguments);
  }
  function options(_x3) { return _options.apply(this, arguments); }
  function _options() {
    _options = _asyncToGenerator(function* (a) {
      var o = arguments.length > 1 && arguments[1] !== undefined ? arguments[1] : {};
      var k = arguments.length > 2 && arguments[2] !== undefined ? arguments[2] : make();
      yield wait(0);
      log.push([a, o.p, k]);
    });
    return _options.apply(this, arguments);
  }
  // A test written by hand of a parameter that is counted.
  function byHand(_x4, _x5) { return _byHand.apply(this, arguments); }
  function _byHand() {
    _byHand = _asyncToGenerator(function* (a, b) {
      if (b === undefined) b = "hand";
      log.push([a, yield wait(b)]);
    });
    return _byHand.apply(this, arguments);
  }
  send(1, 2).then(function () { return send(1, 2, true); })
    .then(function () { return send(1, 2, undefined, 0); })
    .then(function () { return send(1, 2, null, null); })
    .then(function () { return options(3); })
    .then(function () { return options(3, { p: 4 }, 5); })
    .then(function () { return options(3, undefined, undefined); })
    .then(function () { return byHand(6); })
    .then(function () { return byHand(6, 7); })
    .then(function () { print(JSON.stringify(log), hits); }, function (e) { print("threw", e); });
})();
