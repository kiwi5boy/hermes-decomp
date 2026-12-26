// versions: 98 99
// Sentry's replay guard: `state` is inlined into two more functions, so its handler is
// shared by three creators. hermesc inlines `stop` into the handler and into its
// callbacks, and the callback `stop` creates there closes over the creator's scope, not
// the handler's: declared once outside the handler, one creator had it and three used it.
(function () {
  var log = [];
  function attach(api) { var s = state("attach", api); s.handle("start"); return s; }
  function setup(api) { var s = state("setup", api); s.extra = 1; return s; }
  function state(name, api) {
    var active = false;
    var runs = 0;
    function stop() {
      if (active) { active = false; runs += 1; api.done(function (e) { active = true; log.push(name + runs + e); }); }
    }
    return {
      handle: function (event) {
        if (event === "start") { active = true; return; }
        if (event === "stop") { stop(); return; }
        api.later(true, function (w) { stop(); api.later(active, function (v) { stop(); log.push(w + v); }); });
      }
    };
  }
  var api = {
    done: function (f) { f("!"); },
    later: function (ok, f) { if (ok) f("late"); }
  };
  var guards = { state: state, attach: attach, setup: setup };
  var a = guards.attach(api), b = guards.setup(api), c = guards.state("plain", api);
  a.handle("stop"); b.handle("start"); b.handle("other"); c.handle("start"); c.handle("other"); a.handle("other");
  print(log.join(" "));
})();
