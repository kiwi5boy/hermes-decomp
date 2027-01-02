// versions: 96 98 99
// A method whose arguments hold an object or an array is called on its object, as the app
// has it, and each part of the call runs in the app's order.
const log = [];
const note = (name, value) => (log.push(name), value);
const made = (name) => ({
  get post() { return note(name + ".post", function (a, b) { return note(this.name + "!", [this.name, a, b]); }); },
  get x() { return note(name + ".x", 7); },
  name,
});
function one(o, e, id) { return o.post({ url: e.make(id), body: id }); }
function two(o, g) { return o.post([g(1)], { k: g(2) }); }
function plain(o, id) { return o.post({ id, on: false }); }
function inner(o, g) { return o.post({ k: o.post([g(3)], 1) }, g(4)); }
function text(o, g) { return o.post(`a ${g(5).length} b`); }
// The app runs the argument first, or reads the method for itself: neither may change.
function before(o, g) { const a = { k: g(6) }; return o.post(a); }
function apart(o, g) { const post = o.post; const a = { k: g(7) }; note("between"); return post.call(o, a); }
function swapped(o, g) { const post = o.post; const a = g(8), b = g(9); return post.call(o, b, a); }
function twice(o, g) { const a = [g(10)]; return o.post(a, a); }
function branch(o, g, c) { return o.post(c ? g(11) : o.x, [g(12)]); }
function other(o, p, g) { return o.post.call(p, [g(13)]); }
const g = (n) => note("g" + n, "v" + n);
const show = (name, f, ...args) => {
  log.length = 0;
  const value = JSON.stringify(f(...args));
  print(name, value, log.join(" "));
};
show("one", one, made("o"), { make: (id) => note("make", "/" + id) }, 4);
show("two", two, made("o"), g);
show("plain", plain, made("o"), 5);
show("inner", inner, made("o"), g);
show("text", text, made("o"), g);
show("before", before, made("o"), g);
show("apart", apart, made("o"), g);
show("swapped", swapped, made("o"), g);
show("twice", twice, made("o"), g);
show("branch", branch, made("o"), g, true);
show("branch", branch, made("o"), g, false);
show("other", other, made("o"), made("p"), g);
