// A generator try/catch/finally with early returns inside the try and
// variables a closure captures (Discord's _loadForumPostDataForChannelId shape).
var log = [];
function note(x) { log.push(x); return x; }
var store = { batch: function (id, n) { return id > 0 ? [id, n] : []; }, done: function (id, ids) { note("done " + id + " " + ids.length); } };
function* load(id) {
  var ids = store.batch(id, 10);
  try {
    if (ids.length === 0) return;
    var ch = id > 1 ? { guild: id * 2 } : null;
    var g = ch == null ? undefined : ch.guild;
    if (g == null) return;
    var r = yield ids;
    var later = function () { return g + ":" + ids.length + ":" + r; };
    note(later());
  } catch (e) {
    note("caught " + e);
  } finally {
    store.done(id, ids);
  }
}
function step(it, act) {
  try {
    var r = act === 1 ? it.return(9) : act === 2 ? it.throw(8) : it.next(5);
    return r.value + "," + r.done;
  } catch (e) {
    return "threw," + e;
  }
}
function drive(it, a, b) {
  var out = [step(it, a), step(it, b), step(it, 0)];
  print(out.join(" "), log.join());
  log.length = 0;
}
drive(load(0), 0, 0); drive(load(1), 0, 0); drive(load(2), 0, 0);
drive(load(2), 0, 1); drive(load(2), 0, 2); drive(load(2), 1, 0);
