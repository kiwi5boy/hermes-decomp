// More of `new C(…)` with C's constructor inlined by hermesc (see inlined_derived_new.js):
// what the compiler worked out ahead, and what the constructor hands to others.
class Base {
  constructor(name, more) { this.name = name; this.more = more; print("made", name, more === undefined); }
  text() { return JSON.stringify(this); }
}
(function () {
  // The constructor returns from one branch and throws from the other.
  const Kinds = Object.freeze({ CARD: 1, CASH: 2 });
  class Card extends Base {
    constructor(from) {
      super(from.name);
      if (from.type !== Kinds.CARD) throw new Error("not a card: " + from.type);
      this.last = from.last || "";
    }
    twice() { return this.text() + this.last; }
  }
  class Cash extends Base {
    constructor(from) {
      super(from.name);
      if (from.type !== Kinds.CASH) throw new Error("not cash: " + from.type);
      this.coins = from.coins || 0;
    }
    twice() { return this.text() + this.coins; }
  }
  function create(from) {
    if (from.type === Kinds.CARD) return new Card(from);
    else if (from.type === Kinds.CASH) return new Cash(from);
    return new Card(from);
  }
  print(create({ type: 1, name: "a", last: "42" }).twice(), create({ type: 2, name: "b" }).twice());
  try { create({ type: 3, name: "c" }); } catch (e) { print(e.message); }
})();
(function () {
  // It makes a function that reads `this`.
  class Feature extends Base {
    constructor(name, other) { super(name, (x) => this.holds(x), other); this.ask = (x) => this.holds(x); }
    holds(x) { return x === this.name; }
  }
  const one = new Feature("one");
  const two = new Feature("two");
  const three = new Feature("three");
  print(one.more("one"), two.more("one"), two.ask("two"), three.more("three"), three.ask("one"));
})();
(function () {
  // Its object argument, whose properties it only reads.
  class Row extends Base {
    constructor(from) { super("Row"); this.id = from.id; this.label = from.label; this.list = from.list; this.by = from.by; }
    static of(from) { return new Row({ id: from.the_id, label: from.the_label, list: from.the_list, by: from.the_by }); }
    twice() { return this.text() + this.id; }
  }
  print(Row.of({ the_id: 1, the_label: "x", the_list: [7], the_by: 3 }).twice(), new Row({ id: 5 }).twice());
})();
(function () {
  // An argument left out, with a default.
  class Trial extends Base {
    constructor(name, label, flag = false) { super(name); this.label = label; this.flag = flag; }
    twice() { return this.text() + this.flag; }
  }
  const a = new Trial("a", "first");
  const b = new Trial("b", "second", true);
  print(a.twice(), b.twice());
})();
(function () {
  // An object it makes and stores.
  const inner = Symbol("inner");
  class Walk extends Base {
    constructor(list, map) { super("Walk"); this[inner] = { list, map, at: 0 }; }
    next() { const w = this[inner]; return w.map(w.list[w.at++]); }
  }
  class Owner {
    constructor(list) { this.list = list; }
    keys() { return new Walk(this.list, (x) => x[0]); }
    values() { return new Walk(this.list, (x) => x[1]); }
  }
  const owner = new Owner([["k", "v"], ["l", "w"]]);
  const keys = owner.keys();
  print(keys.next(), keys.next(), owner.values().next());
})();
(function () {
  // A class two branches make.
  class Bad extends Error {
    constructor(message, cause) { super(message); this.cause = cause; this.name = "Bad"; }
  }
  function read(text) {
    if (text.length > 3) {
      if (text[0] === "#") throw new Bad("a comment");
      return text;
    }
    throw new Bad("too short", text.length);
  }
  for (const text of ["#abc", "abcd", "a"]) {
    try { print(read(text)); } catch (e) { print(e.name, e.message, e.cause, e instanceof Bad); }
  }
})();
