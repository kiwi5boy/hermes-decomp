function idx(d, ds) { var t = +d; if (isNaN(t)) return NaN; var r, m; ds.forEach(function (x, i) { var c = +x; if (isNaN(c)) { r = NaN; m = NaN; } else { var a = Math.abs(t - c); if (r == null || a < m) { r = i; m = a; } } }); return r; }
function inf(ds) { var lo, hi; ds.forEach(function (x) { if (x === null) { lo = Infinity; hi = undefined; } else { lo = x; hi = x; } }); return [lo, hi, 1 / 0 === Infinity, String(undefined)]; }
print(idx(NaN, [1]), idx(5, [1, 4, 9]), idx(5, [NaN]));
print(inf([null]).join(), inf([2]).join());
