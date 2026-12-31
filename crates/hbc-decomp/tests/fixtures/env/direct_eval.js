// `eval(code)` keeps its code, however the call is written and wherever its value goes.
var seen = 5;
function value(code) { return eval(code); }
function dropped(code) { eval(code); return "done"; }
function chosen(code, plain) {
  var out;
  if (plain) { out = code; } else { out = eval("(" + code + ")"); }
  return out + "!";
}
function twice(o) {
  o.a = eval("1 + 1");
  o.b = eval("2 + 2");
  return o.a + "," + o.b;
}
function extra(code, log) { return eval(code, log("extra")); }
function nothing() { return typeof eval(); }
function guarded(code) {
  try { return eval(code); } catch (e) { return "caught " + e.name; }
}
function looped(codes) {
  var sum = 0;
  for (var i = 0; i < codes.length; i++) { sum += eval(codes[i]); }
  return sum;
}
print(String(value("seen + 1")));
print(dropped("seen = 9"));
print(String(seen));
print(chosen("3 * 4", false));
print(chosen("3 * 4", true));
print(twice({}));
print(String(extra("7", function (s) { print(s); })));
print(nothing());
print(guarded("1 +"));
print(guarded("'fine'"));
print(String(looped(["1", "2", "3"])));
var real = globalThis.eval;
globalThis.eval = function (code, more) { return "mine: " + code + " " + arguments.length; };
print(value("x"));
print(extra("y", function () { return 1; }));
globalThis.eval = real;
