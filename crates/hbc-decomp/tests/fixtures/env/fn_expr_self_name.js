// A named function expression binds its name to itself inside its body. A
// variable the bytecode has no name for takes one from the property it was
// read from, which is often the function's: `const original = host.keys;
// host.keys = function keys(o) { return original(o); }` printed
// `function keys(o) { return keys(o); }`, and the call recursed.
function show(...parts) {
  print(parts.join(" "));
}
function twice(f) {
  return [f(1), f(2)].join();
}

// The outer variable, called: member assignment, argument, returned value.
function outerCalled(host) {
  const original = host.keys;
  host.keys = function keys(o) {
    return "own+" + original(o);
  };
  const press = host.onPress;
  const viaArg = twice(function onPress(n) {
    return "arg+" + press(n);
  });
  show("called", host.keys("a"), viaArg);
}
outerCalled({ keys: (o) => "keys:" + o, onPress: (n) => "outer" + n });

function outerReturned(host) {
  const from = host.load;
  return function load(n) {
    return "ret+" + from(n);
  };
}
show("returned", outerReturned({ load: (n) => "load" + n })(2));

// The outer variable, reached only from a closure nested in the function.
function outerNested(host) {
  const done = host.onDone;
  host.onDone = function onDone() {
    return [1, 2].map((n) => done(n)).join();
  };
  show("nested", host.onDone());
}
outerNested({ onDone: (n) => "done" + n });

// The outer variable, written: the next call sees the new value.
function outerWritten(host) {
  let current = host.next;
  host.next = function next(n) {
    const was = current;
    current = n;
    return was;
  };
  show("written", host.next("b"), host.next("c"), current);
}
outerWritten({ next: "a" });

// Genuine recursion: the name is the function's own, directly and from a
// closure nested in it.
function recursion(host, tree) {
  const facts = [1, 3, 5].map(function fact(n) {
    return n < 2 ? 1 : n * fact(n - 1);
  });
  host.walk = function walk(t) {
    let sum = 1;
    try {
      for (const k of t.kids) sum += walk(k);
    } catch (e) {
      sum = "threw " + e;
    }
    return sum;
  };
  host.countdown = function countdown(n) {
    return [n].map((v) => {
      try {
        return v > 0 ? v + countdown(v - 1) : ".";
      } catch (e) {
        return "threw " + e;
      }
    })[0];
  };
  show("recursion", facts.join(), host.walk(tree), host.countdown(3));
}
recursion({}, { kids: [{ kids: [] }, { kids: [{ kids: [] }] }] });

// The name declared again inside: a parameter, a local, a nested parameter.
function redeclared(host) {
  host.param = function param(p) {
    const param = p.param;
    return [1, 2].map((v) => v + param).join();
  };
  host.item = function item(items) {
    return items.map((item) => item * 2).join();
  };
  show("redeclared", host.param({ param: 4 }), host.item([5, 6]));
  show("names", host.param.name, host.item.name);
}
redeclared({});
