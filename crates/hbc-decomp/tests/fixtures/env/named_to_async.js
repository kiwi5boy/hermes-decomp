// versions: 96 98 99
// A plain generator handed to a helper whose name has `async` in it is still a generator.
(function () {
  function toAsyncList(make) { var out = []; for (var x of make()) { out.push(x); } return out; }
  var generatorSizes = { of: function (make) { return Array.from(make()).length; } };
  function isGenerator(f) { return typeof f().next; }
  var list = toAsyncList(function* () { yield 1; yield 2; return 3; });
  print(list.join(","));
  print(generatorSizes.of(function* named() { yield "a"; yield "b"; }));
  var asyncKind = isGenerator;
  print(asyncKind(function* () { yield 1; }));
})();
