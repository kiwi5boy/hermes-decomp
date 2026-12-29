// Bundled CommonJS bodies behind `__commonJS`: each keeps its module object in the scope of the
// call that made it, so a body runs once however often it is asked for.
function load() {
  var cjs = (f, m) => function () { return m || f((m = { exports: {} }).exports, m), m.exports; };
  var one = cjs((e, m) => { print("one"); e.x = 1; });
  var two = cjs((e, m) => { print("two"); e.y = one().x + 1; });
  var three = cjs((e, m) => { print("three"); m.exports = { z: two().y + one().x }; });
  var a = three(), b = two();
  return { get: () => three().z + b.y, again: () => one().x + a.z };
}
const m = load();
print(m.get(), m.again(), m.get());
