// `++` and `--` on a BigInt: `+c + 1` throws there (BlueWallet's `DescriptorChecksum`).
(function () {
  function sum(s) {
    var c = 1n, cls = 0n, n = 0n;
    for (var ch of s) {
      cls = cls * 3n + (n >> 1n);
      n++;
      if (n === 3n) { c = c * 31n ^ cls; cls = 0n; n = 0n; }
    }
    if (n > 0n) c ^= cls;
    for (var j = 0n; j < 2n; j++) c = c * 7n;
    return c;
  }
  print(String(sum("abcdefgh")), String(sum("")));
  function down(k) { var out = []; for (var i = 3n; i > 0n; i--) out.push(i * k); var o = i--; return out.join() + "," + o + "," + i; }
  print(down(2n));
  // Made by a call: noble-curves' Tonelli-Shanks counts up from `BigInt(2)`.
  function made(s) { var z = BigInt(s); if (s) for (; z % 5n !== 0n; z++); return z; }
  print(String(made(2)), String(made(0)));
  // A string counts, and `-` converts by itself.
  function str(x) { var y = x; y--; var z = x; z++; return [y, z, typeof y].join(); }
  print(str("5"), str({ valueOf: function () { return 8; } }));
})();
