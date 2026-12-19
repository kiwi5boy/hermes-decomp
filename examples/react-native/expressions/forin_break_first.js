// A for-in whose body starts with a test that breaks the loop: joined with the
// enumeration's own test, the loop had no plain test left to match (Discord's
// getMissingFavoriteThreadIds).
function firstFew(o, limit) {
  const out = [];
  for (const k in o) {
    if (out.length >= limit) break;
    if (o[k] == null) continue;
    out.push(k + "=" + o[k]);
  }
  return out.join(",");
}
const o = { a: 1, b: null, c: 3, d: 4 };
print(firstFew(o, 2), firstFew(o, 0), firstFew(o, 9), firstFew({}, 1));
