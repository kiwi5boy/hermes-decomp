// The Hermes builtins hermesc calls (CallBuiltin) where the source has syntax:
// rest parameters (also in an arrow), spread into arrays, calls and `new`, a
// spread `super` call, tagged templates (with per-site identity) and a regexp
// with named groups. Printed, each was a HermesBuiltin call no engine but
// Hermes has.
function rest(a, ...r) { return () => r.length + a; }
function sp(a, b) { return [1, ...a, 2, ...b]; }
function call(f, a) { return f(1, ...a); }
function meth(o, a) { return o.m(...a); }
function mk(C, a) { return new C(...a); }
class B { constructor(...x) { this.x = x; } }
class D extends B { constructor(...a) { super(...a); } }
function tag(s, ...v) { return s.raw.join("|") + "/" + s.join("|") + "/" + v.join(","); }
function tt(x) { return tag`a${x}b\n${x + 1}c`; }
function same() { return ((s) => s)`q`; }
const re = /(?<y>\d{4})-(?<m>\d\d)/;
function grp(s) { return s.match(re).groups.y; }
print(rest(1, 2, 3)(), sp([3, 4], [5]).join(), call((...z) => z.join(), [2, 3]), meth({ m(...z) { return z.length; } }, [1, 2, 3]));
print(mk(Array, [3]).length, new D(1, 2).x.join(), tt(5), same() === same(), grp("2024-05"));
