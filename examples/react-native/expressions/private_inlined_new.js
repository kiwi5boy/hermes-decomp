// `new C(...)` that hermesc inlines: a static factory, a helper object beside
// a derived class, a module-level instance with field initialisers, and a
// function. The inlined body names C's private fields outside C, which does
// not parse; decompiled, each is `new C(...)` again.
class Rect {
  #x; #y;
  constructor(x, y) { this.setX(x); this.setY(y); }
  setX(v) { this.#x = v; }
  setY(v) { this.#y = v; }
  get area() { return this.#x * this.#y; }
  static from(o) { return new Rect(o.x, o.y); }
}
class Named extends Error {
  #code;
  constructor(message, code) {
    super(message);
    if (typeof code === "undefined") { this.#code = 0; } else { this.#code = Number(code); }
  }
  get code() { return this.#code; }
}
const helper = {
  clone(e) { const { message, code } = e; return new Named(message, code); }
};
class Manager {
  #listeners = new Set();
  #calls = 0;
  subscribe(f) { this.#listeners.add(f); this.#calls++; return this.#calls; }
}
const manager = new Manager();
class Box {
  #v;
  constructor(v) { this.#v = v; }
  get() { return this.#v; }
}
function wrap(v) { const b = new Box(v * 2); return b.get() + 1; }
print(Rect.from({ x: 3, y: 4 }).area, helper.clone(new Named("m", "7")).code,
  manager.subscribe(() => 1), manager.subscribe(() => 2), wrap(5), new Rect(2, 5).area);
