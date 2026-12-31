// A module that keeps `this` in a variable of its own, as d3-timer keeps its list of
// timers. The variable was printed as `self`, a browser global's name, which a module
// declares nothing under: the first read of it threw.
const factories = {};
const loaded = {};
globalThis.__d = function (factory, id, deps) {
  factories[id] = [factory, deps];
};
globalThis.__r = function (id) {
  if (!loaded[id]) {
    const module = { exports: {} };
    loaded[id] = module;
    const [factory, deps] = factories[id];
    factory(globalThis, __r, null, null, module, module.exports, deps);
  }
  return loaded[id].exports;
};
__d(function (g, r, i, a, m, e, d) {
  var head, tail, running = 0;
  function Timer(name) { this.name = name; this.next = null; }
  Timer.prototype = {
    constructor: Timer,
    restart: function (call, delay) {
      if (typeof call !== "function") throw new TypeError("callback is not a function");
      delay = delay == null ? 0 : +delay;
      if (!this.next && tail !== this) {
        if (tail) tail.next = this;
        else head = this;
        tail = this;
      }
      this.call = call;
      this.delay = delay;
      running++;
    },
  };
  var flush = [function flush() {
    var out = [];
    for (var t = head; t; t = t.next) out.push(t.name + ":" + t.call(t.delay));
    return out.join(" ") + " of " + running;
  }][0];
  e.Timer = Timer;
  e.flush = flush;
}, 0, []);
var timers = __r(0);
print(timers.flush());
new timers.Timer("a").restart(function (d) { return d + 1; });
new timers.Timer("b").restart(function (d) { return d * 2; }, 4);
print(timers.flush());
