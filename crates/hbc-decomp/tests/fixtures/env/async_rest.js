// versions: 98, 99
// An async function or a generator with a rest parameter steps once at the call, to run its
// parameters: the function that makes it is a wrapper all the same.
(function () {
  var log = [];
  function mk(o, h) {
    return async function (name, ...args) {
      const tx = o.open(name, h ? "rw" : "ro"); let s = tx; if (h) s = args.shift();
      return (await Promise.all([o.run(s, ...args), h && tx]))[0];
    };
  }
  var o = { open: function (a, b) { log.push("open " + a + b); return a + b; }, run: function () { return [].slice.call(arguments).join("|"); } };
  function* plain(...rest) { log.push("start " + rest.length); yield rest; yield* rest; }
  async function wait(first, ...rest) { log.push("wait"); return first + (await rest.length); }
  async function thr(...rest) { throw rest; }
  var arrow = async (a, ...rest) => { log.push("arrow"); await null; return [a, rest.length]; };
  async function both(a = 7, ...rest) { rest.push(await a); return rest; }
  async function parts(a, ...[b, c]) { const d = await b; return [a, d, c]; }
  function* pull(o, ...[x, y = o.n]) { log.push("pull"); yield x; yield y; }
  var self = { k: 5, m: async function (...a) { return this.k + a.length + arguments.length; } };
  var g = plain(1, 2);
  log.push("made");
  log.push(JSON.stringify([g.next(), g.next(), g.next(), g.next()]));
  Promise.all([mk(o, false)("a", 1, 2), mk(o, true)("b", 3, 4), wait("x", 1, 2), thr(1, 2).catch(function (e) { return e; }), self.m(1, 2), arrow(1, 2, 3), both(undefined, 1), both(2), parts(1, 2, 3), [...pull({ n: 4 }, 1)]]).then(function (r) { print(log.join("; ")); print(JSON.stringify(r)); });
  log.push("after");
})();
