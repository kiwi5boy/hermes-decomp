// A `Reflect.construct` written by hand that looks like a constructor hermesc inlined
// (see inlined_derived_more.js), but does not do what `new C(…)` would.
class Base {
  constructor(name) { this.name = name; }
  text() { return JSON.stringify(this); }
}
(function () {
  // Another function reads the variable the constructor's own would.
  class Tick extends Base {
    constructor() { super("Tick"); const me = this; this.get = () => me.name; }
  }
  let me;
  const see = () => (me ? me.name : "none");
  print(see());
  const made = Reflect.construct(Object.getPrototypeOf(Tick), ["Tick"], Tick);
  me = made;
  made.get = () => me.name;
  print(see(), made.get(), new Tick().get());
  me = null;
  print(see());
})();
(function () {
  // The function stored is not the constructor's.
  class Tock extends Base {
    constructor() { super("Tock"); const me = this; this.get = () => me.name; }
  }
  const made = Reflect.construct(Object.getPrototypeOf(Tock), ["Tock"], Tock);
  const me = made;
  made.get = () => me.name + "!";
  print(made.get(), new Tock().get());
})();
(function () {
  // The value changes between two uses, or is used after.
  class Pair extends Base {
    constructor(from) { super("Pair"); this.a = from.v; this.b = from.v; let w = from.w; if (w == null) w = 7; this.w = w; }
  }
  function build(v, w) {
    const made = Reflect.construct(Object.getPrototypeOf(Pair), ["Pair"], Pair);
    made.a = v;
    made.b = v + 1;
    if (w == null) w = 7;
    made.w = w;
    return [made, w];
  }
  function late(v, w) {
    const made = Reflect.construct(Object.getPrototypeOf(Pair), ["Pair"], Pair);
    made.a = v;
    made.b = v;
    if (w == null) w = 7;
    made.w = w;
    return [made, w];
  }
  print(build(1)[0].text(), build(1)[1], late(2)[0].text(), late(2)[1], new Pair({ v: 1 }).text());
})();
(function () {
  // Not the default, and the return is another object's.
  class Flag extends Base {
    constructor(name, on = false) { super(name); this.on = on; }
  }
  const made = Reflect.construct(Object.getPrototypeOf(Flag), ["f"], Flag);
  made.on = 0;
  print(made.text(), new Flag("g").text());
  class Ends extends Base {
    constructor(a) { super("Ends"); if (a.no) throw new Error("no"); this.a = a.a; }
  }
  function other(a) {
    const made = Reflect.construct(Object.getPrototypeOf(Ends), ["Ends"], Ends);
    if (a.no) throw new Error("no");
    made.a = a.a;
    return a;
  }
  print(JSON.stringify(other({ a: 1 })), new Ends({ a: 2 }).text());
})();
