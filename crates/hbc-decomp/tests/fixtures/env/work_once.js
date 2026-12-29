// What the app does once is printed once, and its variable read where it is used:
// each property here counts how often it is asked for.
var asked = 0;
var box = { n: 5 };
Object.defineProperty(box, "BTC_x", { get: function () { asked++; return 4; } });
Object.defineProperty(box, "id", { get: function () { asked++; return "7"; } });
// `000…` + n, read twice
globalThis.pad = function (o, len) { var s = "000" + o.id; return s.substr(s.length - len); };
// a looked-up key, read three times
globalThis.rate = function (o, k) { var r = o["BTC_" + k]; return typeof r === "number" && r > 0; };
// a sum and its carry
globalThis.sum = function (o, lo) { var l = (lo + o.BTC_x) >>> 0; var c = l < lo ? 1 : 0; return [l, c]; };
// negated and compared
globalThis.bits = function (o) { var b = o.BTC_x & -o.n; return b === 0 ? "none" : b > 2 ? "high" : b; };
function T(name, f) { asked = 0; var v = f(); print(name, JSON.stringify(v), asked); }
T("pad", function () { return pad(box, 3); });
T("rate", function () { return rate(box, "x"); });
T("sum", function () { return sum(box, 9); });
T("bits", function () { return bits(box); });
