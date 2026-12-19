// A base class constructor whose first stores hermesc folds into the object it
// allocates for `this` (a literal with parent new.target.prototype, values that
// are not literals filled in by slot), and an object literal with `__proto__`.
class Bag {
  constructor(tag) { this.items = []; this.count = 0; this.tag = tag; this.kind = "bag"; }
  add(x) { this.items.push(x); this.count++; return this; }
  *entries() { for (const [i, x] of this.items.entries()) yield [i, x]; }
}
const b = new Bag("t").add("a").add("b");
print(b instanceof Bag, b.count, b.tag, b.kind, JSON.stringify([...b.entries()]));
print(Object.keys(b).join(","));
const proto = { hi() { return "hi " + this.name; } };
function make(n) { return { __proto__: proto, name: n, k: [n] }; }
print(make("z").hi(), Object.getPrototypeOf(make("q")) === proto, Object.keys(make("w")).join(","));
