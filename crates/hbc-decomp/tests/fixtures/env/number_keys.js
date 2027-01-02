// versions: 96 98 99
// `o[0] = v` is a store by value with the constant in a register. In the key's
// place it read as slot 0 of the literal's shape: `o.a = v`.
(function (read) {
  function after(v) {
    var o = { a: null };
    print(read(o));
    o[0] = v;
    return read(o);
  }
  function two(v) {
    var o = { a: read(v), b: 2 };
    o[1] = read("z");
    o[0] = v;
    return read(o);
  }
  function branch(v, on) {
    var o = { a: null, b: 1 };
    print(read(o));
    if (on) o[1] = v;
    return read(o);
  }
  function list(v) {
    var o = [read(v), 1];
    print(read(o));
    o[0] = v;
    return read(o);
  }
  // Each number is loaded once, far above its use.
  function kinds(on) {
    var A = {}, B = {};
    A[A.X = 0] = "X";
    A[A.Y = 1] = "Y";
    if (on) print(read(A));
    try { read(on); } catch (e) { print(e); }
    for (var i = 0; i < 2; i++) print(i);
    B[B.P = 0] = "P";
    B[B.Q = 1] = "Q";
    B[B.R = 2] = "R";
    return read(A) + read(B);
  }
  // A handler changes it.
  function caught(f) {
    var k = 0, o = { a: null, b: null };
    try { f(); } catch (e) { k = 1; }
    print(read(o));
    o[k] = "set";
    return read(o);
  }
  print(after(7));
  print(kinds(true), kinds(false));
  print(caught(function () {}), caught(function () { throw 1; }));
  print(two(6));
  print(branch(5, true), branch(5, false));
  print(list(4));
})(function (x) {
  return JSON.stringify(x);
});
