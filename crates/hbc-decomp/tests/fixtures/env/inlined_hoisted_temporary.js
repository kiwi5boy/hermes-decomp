// versions: 98 99
// TypeScript's `__awaiter`: a temporary declared outside the generator (`var i`), in a
// function hermesc inlines into a second one. Each has its own `i`, which nothing but the
// generator writes or reads.
(function () {
  function awaiter(self, a, b, body) { var g = body.call(self); return g.next().value + g.next().value; }
  var clients = { get: function (n) { return n > 1 ? { run: function () { return "ran" + n; } } : undefined; } };
  function capture(o) {
    var isManual = o.isManual;
    var i;
    return awaiter(this, undefined, undefined, function* () {
      yield isManual ? "manual:" : "auto:";
      yield (i = clients.get(isManual ? 2 : 1)) === null || i === undefined ? "none" : i.run();
    });
  }
  function captureAppStart() { return capture({ isManual: true }); }
  var api = { capture: capture, captureAppStart: captureAppStart };
  print(api.capture({ isManual: false }), api.captureAppStart(), api.capture({ isManual: 1 }));
})();
