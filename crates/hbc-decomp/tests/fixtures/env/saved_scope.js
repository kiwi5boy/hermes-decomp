// A generator's block scope, saved in a slot: the loop is entered from its head and
// after a `yield`, and what follows reads the scope from either.
function* read(first) {
  let value = first;
  const fns = [];
  while (value === undefined) {
    const race = yield "race";
    const { stop, other } = race;
    if (stop || other) return "stopped";
    value = yield "value";
    fns.push(() => race);
  }
  return value;
}
function* wait() {
  let value;
  if (value === undefined) {
    while (true) {
      const { stop, other } = yield* inner("race");
      if (stop || other) return;
      value = yield* inner("value");
      if (value !== undefined) break;
    }
  }
  return value;
}
function* inner(x) { return yield x; }
function* once() {
  let value;
  while (value === undefined) {
    const got = yield* inner("race");
    const { stop, other } = got;
    if (stop || other) return;
    value = yield* inner("value");
  }
  return value;
}
function drive(name, gen, sends) {
  const g = gen();
  const seen = [];
  let step = g.next();
  for (const s of sends) {
    if (step.done) break;
    seen.push(String(step.value));
    step = g.next(s);
  }
  print(name, seen.join(","), step.done, String(step.value));
}
for (const [n, g] of [["read", read], ["wait", wait], ["once", once]]) {
  drive(n, g, [{}, 5]);
  drive(n, g, [{}, undefined, {}, 7]);
  drive(n, g, [{ stop: 1 }]);
  drive(n, g, [{}, undefined, { other: 1 }]);
}
drive("given", () => read(3), []);
