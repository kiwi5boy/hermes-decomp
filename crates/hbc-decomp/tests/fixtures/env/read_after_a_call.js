// versions: 96 98 99
// A property or a captured variable a call changes, read after the call: the read must not
// be printed above it, nor the call below the read.
(function () {
  var n = 0;
  globalThis.fill = function (o) { "noinline"; o.seen = (o.seen || "") + "s"; n++; return ["ran" + n]; };
  globalThis.sum = function (o) { "noinline"; var t = fill(o); return o.seen + t; };
  globalThis.late = function (o) { "noinline"; var t = fill(o).join(); return [o.seen, t]; };
  globalThis.count = function (o) { "noinline"; var t = fill(o); return n + ":" + t; };
  globalThis.first = function (o) { "noinline"; var s = o.seen; var t = fill(o); return t + s; };
  globalThis.key = function (o) { "noinline"; var t = fill(o); return { a: o.seen, b: t[0], c: o.seen.length }; };
  globalThis.pick = function (o) { "noinline"; var t = fill(o); return o.seen === "ss" ? t : o.seen; };
  globalThis.two = function (o) { "noinline"; var a = fill(o), b = fill(o); return b + a + o.seen; };
  globalThis.tpl = function (o) { "noinline"; var t = fill(o); return `${o.seen}-${t}`; };
  globalThis.set = function (o) { "noinline"; var t = fill(o); o[o.seen] = t; return JSON.stringify(o); };
  var o = { seen: "u" };
  print(fill(o).join(), o.seen.concat("!"));
  print(sum({}), late({}).join(), count({}), first({ seen: "f" }), JSON.stringify(key({})));
  print(pick({ seen: "s" }).join(), pick({}), two({}), tpl({}), set({}));
})();
