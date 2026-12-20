// versions: 98 99
// Machines the lift leaves raw today: a yield, and an await, inside a for...of
// inside try/finally. Their wrappers keep the status, label and parked scope;
// later states create closures over the parked variables, one of which takes
// a parameter of the same name as a parked variable.
var out = [];
function* walk(items, tag) {
  try {
    for (var x of items) {
      var seen = yield x;
      out.push(((seen) => tag + seen)(x) + ":" + seen);
    }
  } finally {
    out.push("done:" + tag);
  }
}
async function drain(items, tag) {
  var total = 0;
  try {
    for (var x of items) {
      var got = await Promise.resolve(x * 10);
      total += ((got) => got + 1)(got);
    }
  } finally {
    out.push("drained:" + tag + ":" + total);
  }
  return total;
}
var g = walk([1, 2, 3], "w");
g.next();
g.next("a");
g.return(9);
var h = walk([4], "v");
h.next();
h.next("b");
h.next("c");
drain([1, 2], "d").then(function (t) { out.push(t); print(out.join(" | ")); });
