// A helper inlined into a loop, whose original is kept too: the closure it makes has two
// creators, and the loop's variables are still one set per round.
function install(con, names) {
  var hook = { s: 1, log: [] };
  function wrap(method, quiet) {
    var original = con[method];
    if (!quiet) { hook.log.push(method); }
    con[method] = function () { return hook.s + method + original(); };
  }
  hook.wrap = wrap;
  for (var i = 0; i < names.length; i++) { wrap(names[i], true); }
  return hook;
}
var con = {
  p: function () { return 'P'; },
  q: function () { return 'Q'; },
  r: function () { return 'R'; }
};
var h = install(con, ['p', 'q']);
h.wrap('r', false);
print(con.p(), con.q(), con.r(), h.log.join());
