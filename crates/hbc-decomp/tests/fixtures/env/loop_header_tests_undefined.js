// Loops whose first steps lead to a test of `undefined`. Only an iterator's are printed ahead
// of the loop, for the for-of and for-in recognisers; these were too, and ran once: bech32's
// alphabet (BlueWallet 1605) then looked at its first letter for ever.
function table(letters) {
  var values = {};
  for (var z = 0; z < letters.length; z++) {
    var x = letters.charAt(z);
    if (values[x] !== undefined) throw new TypeError(x + " is ambiguous");
    values[x] = z;
  }
  return { decode: function (c) { return values[c]; }, size: letters.length };
}
function firstGap(rows, size) {
  for (var i = 0; ; i++) {
    var row = rows[i];
    print("row " + i);
    if (row === undefined) return i;
    if (i > size) break;
    print(row);
  }
  return -1;
}
function drain(queue) {
  var sum = 0;
  while (true) {
    var item = queue.next();
    print("got " + item);
    if (item === undefined) break;
    sum += item;
  }
  return sum;
}
function* lengths(words) {
  for (var i = 0; ; i++) {
    var word = words[i];
    if (word === undefined) return "end";
    yield word.length;
  }
}
function keysAndItems(o, list) {
  var out = "";
  for (var k in o) { if (k === "skip") continue; out += k; }
  for (const v of list) { if (v === undefined) continue; out += v; }
  return out;
}
function tried(f) { try { return JSON.stringify(f()); } catch (e) { return e.name + ": " + e.message; } }
var items = [3, 4];
print(tried(function () { return table("qpz"); }), table("qpz").decode("z"));
print(tried(function () { return table("qpzp"); }));
print(firstGap(["a", "b"], 9), firstGap(["a", "b", "c", "d"], 1));
print(drain({ next: function () { return items.shift(); } }));
print(tried(function () { return [...lengths(["one", "three"])]; }));
print(keysAndItems({ a: 1, skip: 2, b: 3 }, [1, undefined, 2]));
