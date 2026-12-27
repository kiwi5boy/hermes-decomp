// versions: 96 98 99
// d3's timer list: a variable of the module takes `this` in one branch only.
// Spelled like the local that holds `this`, the store was dropped, and each
// timer became the head of the list.
(function () {
  let head, tail;
  function Timer(name) { this.name = name; this.next = null; }
  Timer.prototype.start = function (at) {
    if (!this.next && tail !== this) {
      if (tail) tail.next = this;
      else head = this;
      tail = this;
    }
    this.at = at;
    return this;
  };
  globalThis.timer = function (name, at) { return new Timer(name).start(at); };
  globalThis.names = function () {
    const out = [];
    for (let t = head; t; t = t.next) out.push(t.name + t.at);
    return out.join();
  };
})();
globalThis.timer("a", 1);
globalThis.timer("b", 2);
globalThis.timer("c", 3).start(4);
print(globalThis.names());
