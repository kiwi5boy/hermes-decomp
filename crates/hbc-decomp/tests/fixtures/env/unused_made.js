"use strict";
// What a `new` passes its constructor, and the parent `super.m()` starts at, are not ours to print.
class Base { constructor(n) { this.n = n; } show() { return "base " + this.n; } }
class Kid extends Base { show() { return "kid of " + super.show(); } }
var log = [];
function supports(name) {
  try { new globalThis[name](""); return true; } catch (e) { return false; }
}
function Point(x) { this.x = x; log.push("made " + x); }
function several(n) { new Point(n); new Point(n + 1); return new Point(n + 2).x; }
print(new Kid(3).show());
print(supports("Error"), supports("Missing"));
print(several(1), log.join());
var bare = Object.create(Base.prototype); bare.n = 9;
print(bare.show(), Object.getPrototypeOf(Kid) === Base);
var seen = 0, trap = { get prototype() { seen++; return {}; } };
Object.create(trap.prototype); print(seen);
