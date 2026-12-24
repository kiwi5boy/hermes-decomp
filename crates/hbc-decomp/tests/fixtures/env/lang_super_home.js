// versions: 98 99
// Whose `super`: an arrow in an object literal reads the enclosing method's, a
// method of the literal the literal's own, an arrow in that method the literal's.
var out = [];
class Base { who() { return "base:" + this.tag; } }
class Own extends Base {
  constructor() { super(); this.tag = "own"; }
  who() { return "not this one"; }
  table() {
    return { __proto__: { who() { return "literal proto"; } }, tag: "lit", ask: () => super.who() };
  }
}
var proto = { who() { return "proto:" + this.tag; } };
var lit = {
  __proto__: proto,
  tag: "lit",
  who() { return "own:" + super.who(); },
  later() { return () => super.who(); },
};
out.push(new Own().table().ask(), lit.who(), lit.later()());
print(out.join(","));
