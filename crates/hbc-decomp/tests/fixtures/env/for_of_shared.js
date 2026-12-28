// versions: 96 98 99
// A loop variable of a generator that a function above the loop reads, and one read
// after the loop: the loop writes the variable declared outside it.
function* calls(list) {
  var x;
  const out = [];
  const show = () => out.push("saw " + x);
  for (x of list) { show(); yield x; }
  show();
  return out;
}
function* inner(list) {
  for (var x of list) { yield* (function* () { yield x + 1; })(); }
  return x;
}
print(JSON.stringify([...calls([1, 2])]));
const g = calls([1, 2]); g.next(); g.next(); print(JSON.stringify(g.next()));
const h = inner([3, 4]); print(JSON.stringify([h.next(), h.next(), h.next()]));
