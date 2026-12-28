// `new` of a constructor hermesc knows: an allocation and a plain call.
(function () {
function Point(x, y, z, w) { if (x === "no") return; try { this.x = x; this.y = y; this.z = z; this.w = w; } catch (e) { print(e); } }
Point.prototype.sum = function () { return this.x + this.y + (this.z || 0) + (this.w || 0); };
function Maybe(a) { try { this.a = a; if (a > 1) return { other: a }; } catch (e) { print(e); } }
Maybe.prototype.kind = function () { return "maybe"; };
function wrap(p) { if (p instanceof Point) return p; return new Point(p, 1); }
function build(n) {
  var p = new Point(n, 2);
  p.extra = n;
  return p;
}
function pair(a, b) { return [new Point(a, b, 1, 1), new Point(b, a, 2, 2)]; }
print(build(3).sum(), build(4).extra, build(5) instanceof Point);
print(wrap(7).sum(), wrap(build(8)).sum());
print(pair(1, 2).map(function (p) { return p.sum(); }).join());
print(new Maybe(1).a, new Maybe(5).other, new Maybe(1).kind(), new Maybe(5).kind === undefined);
print(new Point("no", 1).x, new Point(new Point(1, 2).sum(), 10).sum());
globalThis.keep = [build, wrap, pair, Point, Maybe];
})();
