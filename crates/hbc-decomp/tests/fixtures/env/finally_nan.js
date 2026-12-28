// `NaN` equals nothing, itself included: comparing two copies of a `finally` went on for
// ever where one was in the `try` (Discord 30863, date-fns).
function f(xs, n) {
  try {
    for (const x of xs) { if (x === n) return NaN; if (x > n) return -x; }
    return new Date(NaN).getTime();
  } catch (e) { return [NaN, e.name]; } finally { print("fin", n); }
}
function* g(xs, n) { try { for (const x of xs) { if (x === n) return NaN; yield x; } return 1; } finally { print("fin", NaN); } }
for (const n of [0, 1, 2, 9]) { print(String(f([1, 2], n))); print(String([...g([1, 2], n)])); }
print(String(f(null, 1)));
