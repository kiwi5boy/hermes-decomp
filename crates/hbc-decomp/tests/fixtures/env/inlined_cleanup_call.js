// versions: 98 99
// A cleanup function kept in a variable that is `null` until it is set and again once it
// has run: hermesc inlines the call and reads the callee's own variables through the closure
// (`GetClosureEnvironment`). A slot that also held `null` still tells which closure it is.
// `target` is read off the global object before each call, as `document` is.
globalThis.target = { on: function (k) { this.keys = (this.keys || "") + k; } };
(function () {
  var teardown = null;
  var log = [];
  function setup(name) {
    if (teardown) return;
    var count = 0;
    function onKey() { count++; log.push(name + count); }
    log.push("on " + name);
    teardown = function () {
      log.push("off " + name + " " + count);
      target.on("x", onKey);
      target.on("y", onKey);
      teardown = null;
    };
    return onKey;
  }
  function stop() {
    if (teardown != null) teardown();
  }
  var api = globalThis.api = { setup: setup, stop: stop };
  var k = api.setup("a");
  k(); k();
  api.stop(); api.stop();
  api.setup("b")();
  api.stop();
  print(log.join(","), teardown, target.keys);
})();
