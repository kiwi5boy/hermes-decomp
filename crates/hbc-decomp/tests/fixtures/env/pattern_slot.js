// versions: 96 98 99
// A captured variable only a pattern assigns, and an inner function with a captured variable of
// its own: each keeps its own name (`closure_0 = later(() => closure_0(false))` called the timer).
globalThis.later = function (f) { globalThis.kept = f; return 7; };
globalThis.mk = function (useState) {
  const pair = useState("on");
  const first = pair[0];
  const set = pair[1];
  print("first " + first + first);
  return function effect() {
    const timer = globalThis.later(() => { set(false); });
    return () => { print("cancel " + timer); };
  };
};
const cancel = globalThis.mk((v) => [v, (x) => print("set " + x)])();
globalThis.kept();
cancel();
// One name in each branch's own scope, both assigned by a pattern.
globalThis.pick = function (kind, o) {
  if (kind === 1) {
    const { id, name } = o.a;
    return [1, 2, 3].filter((x) => x === id).map((x) => name + x);
  }
  const { id, name } = o.b;
  return [4, 5, 6].filter((x) => x !== id).map((x) => x + name);
};
print(globalThis.pick(1, { a: { id: 2, name: "a" } }).join());
print(globalThis.pick(2, { b: { id: 5, name: "b" } }).join());
