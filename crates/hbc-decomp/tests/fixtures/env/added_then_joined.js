// `n + ", " + (i + 1)` adds before it joins.
(function () { function a(o, i) { return o.length + "," + (i + 1); } function b(i) { return "k" + (i - 1 + 1); } function c(o, i) { var j = i * 2; return o.length + "," + (j + 1); } function d(i) { var s = i + 1; return `<${s + 1}>` + (s + 2) + "x"; } function e(o, i) { i = +i; return o.length + "-" + (i + 1) + (i + o.n + 3); }
print(a([], 2), b(3), c([], 2), d(1), e([], 2), e({ length: 1, n: 4 }, 3)); globalThis.k = [a, b, c, d, e]; })();
