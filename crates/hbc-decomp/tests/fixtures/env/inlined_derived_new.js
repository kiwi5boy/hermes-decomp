// `new C(…)` of a class that extends another, with C's constructor inlined by hermesc:
// `Reflect.construct(Object.getPrototypeOf(C), […], C)`, then the rest of the constructor on
// the new object. It is `new C(…)` when all the constructor does is there.
class Message {
  constructor(name, fields, options) {
    this.name = name;
    this.fields = fields || [];
    this.options = options;
    print("made", name, this.fields.length);
  }
  text() { return this.name + ":" + JSON.stringify(this); }
}
(function () {
  // Work before `super` only.
  class Stamp extends Message {
    constructor() { super("Stamp", [{ no: 1, name: "seconds" }, { no: 2, name: "nanos" }]); }
    twice() { return this.text() + this.fields.length; }
  }
  print(new Stamp().twice());
})();
(function () {
  // Arguments, and work after `super`.
  class Label extends Message {
    constructor(label, size) { super(label); this.label = label; this.size = size; }
    twice() { return this.text() + this.size; }
  }
  const label = new Label("wide", 7);
  label.more = true;
  print(label.twice());
})();
(function () {
  // A call after `super`: made once, not twice.
  class Counted extends Message {
    constructor(n) { super("Counted"); this.n = n; count(this); }
    twice() { return this.text() + this.n; }
  }
  let seen = 0;
  function count(o) { seen += o.n; print("counted", seen); }
  print(new Counted(3).twice(), seen);
})();
(function () {
  // A class field, set by the constructor after `super`.
  class Field extends Message {
    size = 4;
    constructor() { super("Field"); this.last = this.size; }
    twice() { return this.text() + this.size; }
  }
  print(new Field().twice());
})();
(function () {
  // Not the constructor's: the caller's own object of the parent's making.
  class Own extends Message {
    constructor(a) { super("Own"); this.a = a; }
    twice() { return this.text(); }
  }
  const own = Reflect.construct(Object.getPrototypeOf(Own), ["other"], Own);
  own.a = 1;
  print(own.twice(), new Own(2).twice());
})();
(function () {
  // No constructor of its own.
  class Plain extends Message { twice() { return this.text(); } }
  print(new Plain("plain", [1]).twice());
})();
