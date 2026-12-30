// versions: 98, 99
// Defaults that are more than a value: a call, a read no one uses, one below a pattern.
(function () {
  var log = [], NET = { get NETWORK() { log.push("net"); return "n"; } }, B = { from: function (a) { log.push("from"); return a; } };
  globalThis.Buf = B; globalThis.NETS = NET;
  function Tx(b = Buf.from([2, 0, 0])) { this.tx = b; log.push("tx " + this.tx.length); }
  class T2 { constructor(b = Buf.from([2, 0, 0, 0])) { this.tx = b; log.push("t2 " + this.tx.length); } }
  function unused(a, net = NETS.NETWORK) { log.push("u " + a); return a; }
  function flagged(on = true) { log.push(on); return function () { on = !on; return on; }; }
  function pat({ s, h }, now = Buf.from([1])) { return [s, h, now]; }
  new Tx(); new Tx([1]); new T2(); new T2([1]); unused(1); unused(1, 2); flagged()(); flagged(0)();
  print(log.join("; ")); print(Tx.length, unused.length, flagged.length, JSON.stringify(pat({ s: 1, h: 2 })));
})();
