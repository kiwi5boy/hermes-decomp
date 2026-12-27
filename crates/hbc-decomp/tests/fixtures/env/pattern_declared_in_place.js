// versions: 96 98 99
// A pattern declares its names where it stands (`const { a, b } = x;`). A name
// set again is a `let`, and one the closures of every round share (Hermes has
// no binding per round here) keeps its declaration above the loop.
globalThis.area = function (box) {
  const { width, height } = box;
  return width * height;
};
globalThis.counter = function (start) {
  let { count, step } = start;
  return function () { count += step; return count; };
};
globalThis.again = function (list) {
  const out = [];
  for (const item of list) {
    let { name, size } = item;
    if (size > 1) ({ name, size } = item.inner);
    out.push(function () { return name + size; });
  }
  return out.map((f) => f());
};
globalThis.pair = function (list) {
  const [first, , third] = list;
  return () => first + third;
};
print(area({ width: 3, height: 4 }));
const next = counter({ count: 1, step: 2 });
print(next(), next());
print(again([{ name: "a", size: 1 }, { name: "b", size: 2, inner: { name: "c", size: 3 } }]).join());
print(pair([1, 2, 3])());
