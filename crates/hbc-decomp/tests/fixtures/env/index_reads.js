// Reads by index of what is a list, which may print as an array pattern, and of what may
// not be one: an object with numbered keys, a text, a list on one way only.
function parts(s) { var p = s.split("-"); var a = p[0], b = p[1], c = p[2]; return [c, b, a]; }
function pair(a) { var p = [a, a + 1, 3]; if (a > 1) p = [a, 9, 4]; var x = p[0], y = p[1], z = p[2]; return [z, y, x]; }
function rgb(c) { var r = c[0], g = c[1], b = c[2]; return [b, g, r]; }
function spell(s) { var a = s[0], b = s[1], c = s[2]; return [c, b, a]; }
function either(s, o) { var p = o; if (s) p = s.split(":"); var a = p[0], b = p[1], c = p[2]; return [c, b, a]; }
function make(n) { return { 0: n, 1: n + 1, 2: n + 2, n: n }; }
function made(f, n) { var m = f(n); var a = m[0], b = m[1], c = m[2]; return [c, b, a]; }
function most() { var a = arguments[0], b = arguments[1], c = arguments[2]; return [c, b, a]; }
function none(f) { try { return f(null); } catch (e) { return e instanceof TypeError; } }
print(parts("x-y-z").join(), pair(1).join(), pair(2).join(), most(4, 7, 5).join());
print(rgb([1, 2, 3]).join(), rgb({ 0: 4, 1: 5, 2: 6 }).join());
print(spell("abc").join(), spell("\uD83D\uDE00z")[0], spell("\uD83D\uDE00z")[2].length);
print(either("a:b:c").join(), either("", { 0: 1, 1: 2, 2: 3 }).join());
print(made(make, 5).join(), none(rgb), none(parts));
