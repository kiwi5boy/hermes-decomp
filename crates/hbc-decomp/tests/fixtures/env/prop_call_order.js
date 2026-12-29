// The calls that give an object its properties keep their order. The second property's call
// folded into the literal, above the first's, which stayed a store below it.
(function () {
  var log = [];
  function say(x) { log.push(x); return x; }
  function build(item, popular, on) {
    return {
      name: item.name,
      amenities: item.amenities.map(function (a) { return say("map " + a.name); }),
      isPopular: popular.some(function (p) { return say("some " + p.name) && p.name === item.name; }),
      isSelected: on, isTemporary: on, isLast: false
    };
  }
  var list = [{ name: "pool", amenities: [{ name: "sauna" }, { name: "bar" }] }];
  var out = list.map(function (item) { return build(item, [{ name: "gym" }, { name: "pool" }], true); });
  print(JSON.stringify(out));
  print(log.join("; "));
  function nested(items, popular, on) {
    return items.map(function (item) {
      return {
        name: item.name,
        subs: item.subs.map(function (sub) {
          return {
            name: sub.name,
            amenities: sub.amenities.map(function (a) { return say("map " + a.name); }),
            isPopular: popular.some(function (p) { say("some " + p.name); return p.name === sub.name; }),
            isSelected: on, isTemporary: on, isLast: false
          };
        })
      };
    });
  }
  log = [];
  print(JSON.stringify(nested([{ name: "a", subs: list }], [{ name: "gym" }], false)));
  print(log.join("; "));
  // A property read after a call that changes it.
  function Counter() { this.n = 0; }
  Counter.prototype.bump = function (x) { this.n += x; return this.n; };
  Counter.prototype.report = function (xs) {
    var self = this;
    return { sums: xs.list.map(function (x) { return self.bump(x); }), total: this.n, max: 9, unit: "kg" };
  };
  print(JSON.stringify(new Counter().report({ list: [1, 2, 3] })));
})();
