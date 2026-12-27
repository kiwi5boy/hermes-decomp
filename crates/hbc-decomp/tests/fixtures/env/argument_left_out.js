// versions: 96 98 99
// A helper called with one argument fewer in one place, and inlined there: the slot of the
// parameter left out is never stored, and the closures read `undefined` from it (Sentry's
// `instrumentFetch(onFetchResolved, skip)`, CoachRX module 1348, Discord 861).
(function (global) {
  var handlers = {};
  function fill(obj, key, wrap) { obj[key] = wrap(obj[key]); }
  function trigger(kind, data) { handlers[kind](data); }
  function instrument(onDone, skip) {
    if (skip && !global.native) return;
    fill(global, "load", function (original) {
      return function () {
        var args = Array.prototype.slice.call(arguments);
        var data = { args: args };
        if (!onDone) trigger("load", { args: args, start: true });
        return original.apply(global, args).then(function (response) {
          if (onDone) onDone(response);
          else trigger("load", { args: args, response: response });
          return response;
        }, function (error) {
          trigger("load", { args: args, error: error, data: data });
          throw error;
        });
      };
    });
  }
  global.native = true;
  global.instrument = instrument;
  global.addStart = function (handler, skip) {
    handlers.load = handler;
    (function () { instrument(undefined, skip); })();
  };
  global.addEnd = function (handler) {
    handlers.end = handler;
    (function () { instrument(function (r) { trigger("end", { end: r }); }); })();
  };
  function now(v, bad) {
    return { then: function (yes, no) { try { return now(bad ? no(v) : yes(v)); } catch (e) { return now(e, true); } } };
  }
  global.load = function (a) { return now("got " + a, a === "bad"); };
  var original = global.load;
  function show(h) { return function (d) { print(h, JSON.stringify(d)); }; }
  global.addStart(show("start"), "skip");
  global.load("one"); global.load("bad");
  global.load = original;
  global.addEnd(show("end"));
  global.load("two");
  global.load = original;
  global.instrument(function (r) { print("own", r); });
  global.load("three");
})(typeof globalThis !== "undefined" ? globalThis : this);
