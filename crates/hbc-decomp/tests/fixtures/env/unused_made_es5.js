// What a `new` passes its constructor is not ours to print; an `Object.create` the app wrote is.
var log = [];
function supports(name) {
  try { new globalThis[name](""); return true; } catch (e) { return false; }
}
function Point(x) { this.x = x; log.push("made " + x); }
function several(n) { new Point(n); new Point(n + 1); return new Point(n + 2).x; }
print(supports("Error"), supports("Missing"));
print(several(1), log.join());
var bare = Object.create(Point.prototype); bare.n = 9;
print(bare.n, bare instanceof Point);
var seen = 0, trap = { get prototype() { seen++; return {}; } };
Object.create(trap.prototype); print(seen);
