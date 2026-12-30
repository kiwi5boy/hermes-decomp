// Two updates of one element or property in a row, the second reading the first: ed25519
// clamps a key this way (`d[31] &= 127; d[31] |= 64`), and a 64-bit multiply carries.
(function () {
  function clamp(seed) {
    var d = seed.slice(0);
    d[0] &= 248;
    d[31] &= 127;
    d[31] |= 64;
    return d;
  }
  function carry(a, b) {
    var c = [0, 0];
    c[0] += a * b;
    c[1] += c[0] >>> 16;
    c[1] += a;
    c[1] &= 0xffff;
    c[0] &= 0xffff;
    c[0] += b;
    return c;
  }
  function named(o, k) {
    o.total = o.total + k;
    o.total = o.total * 2;
    o[k] = o[k] + 1;
    o[k] = o[k] * 3;
    return o;
  }
  // The second does not read the element itself, but what it calls does.
  function through(o, read) {
    o.n = 5;
    o.n = read(o) + 1;
    return o.n;
  }
  // A setter sees both stores.
  function seen(o) {
    o.v = 1;
    o.v = 2;
  }
  var seed = [];
  for (var i = 0; i < 32; i++) seed.push(255 - i);
  seed[31] = 200;
  var d = clamp(seed);
  print(d[0], d[31]);
  print(carry(70000, 3).join());
  var o = named({ total: 4, 3: 10 }, 3);
  print(o.total, o[3]);
  print(through({ n: 1 }, function (x) { return x.n; }));
  var log = [];
  seen({ set v(x) { log.push(x); } });
  print(log.join());
})();
