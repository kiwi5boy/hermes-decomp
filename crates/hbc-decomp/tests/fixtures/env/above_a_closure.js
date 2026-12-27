// versions: 98 99
// A function kept in a variable and inlined where it is called: its body reads the scope
// above its own through it (Sentry's click detector: the handlers' remove function).
(function (global) {
  var handlers = [];
  function add(fn) {
    if (handlers) handlers.push(fn);
    return function () {
      var at = handlers ? handlers.indexOf(fn) : -1;
      if (at > -1) handlers.splice(at, 1);
    };
  }
  global.Detector = function (name, log) {
    var self = this;
    this.clicks = [name];
    var remove = add(function (e) { self.clicks.push(name + ":" + e); });
    this.stop = function () {
      remove();
      self.clicks = [];
      log.push("stopped " + name);
    };
  };
  global.fire = function (e) { handlers.forEach(function (h) { h(e); }); return handlers.length; };
  var log = [];
  var a = new global.Detector("a", log), b = new global.Detector("b", log);
  print(global.fire("one"), a.clicks.join(), b.clicks.join());
  a.stop();
  print(global.fire("two"), a.clicks.join(), b.clicks.join());
  b.stop();
  b.stop();
  print(global.fire("three"), a.clicks.join(), b.clicks.join(), log.join());
})(typeof globalThis !== "undefined" ? globalThis : this);
