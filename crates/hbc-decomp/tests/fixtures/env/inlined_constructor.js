// An inlined `new` whose constructor reads a variable of the function that
// made it. hermesc inlines `new Queue(n)` into `use`, which reaches `setup`'s
// `limit` only through the closure: the copy becomes `new Queue(name)` again.
// The object it fills was the caller's `this`, and `Queue`, assigned in
// `setup` to the module's variable, became a `class` there that shadowed it.
let Queue;
function setup(limit) {
  Queue = function Queue(name) { this.name = name; this.limit = limit; this.items = []; };
  return new Queue("a");
}
function use(n) {
  const q = new Queue(n);
  q.items.push(1);
  return q.name + q.limit + q.items.length + (q instanceof Queue);
}
print(setup(3).limit);
print(use("b"));
print(use("c"));
