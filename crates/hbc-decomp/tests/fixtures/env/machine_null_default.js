// A null default whose tail is shared, inside a `try`, inside a loop: the way
// round the loop reaches the tail from after the `try` too, and it was taken
// for code past the `try`, printed in the first arm and lost in the other.
var log = [];
var api = {
  lookup: function (id) { return id === "none" ? undefined : { id: id, owner: id === "own" ? "me" : null }; },
  check: function (name) { log.push("check " + name); return name.length > 0; },
  approve: function (r) { if (r.id === "bad") throw new Error("approve " + r.id); log.push("approve " + JSON.stringify(r)); return r; }
};
function drive(gen) {
  return new Promise(function (ok, no) {
    function step(k, v) { var r; try { r = gen[k](v); } catch (e) { return no(e); } if (r.done) ok(r.value); else Promise.resolve(r.value).then(function (x) { step("next", x); }, function (e) { step("throw", e); }); }
    step("next");
  });
}
function* bulk(ids, user, plan) {
  var done = 0;
  for (var id of ids) {
    var found = api.lookup(id);
    if (!found) { log.push("skip " + id); continue; }
    var seen = api.check(user ?? "");
    var basic = plan?.id === "basic";
    var opts = { id: found.id, by: null, seen: null, owner: null };
    opts.by = user ?? "nobody";
    opts.seen = seen;
    opts.owner = found.owner ?? "nobody";
    api.approve(opts);
    if (basic || !seen) continue;
    done++;
  }
  if (done > 0) log.push("done " + done);
  yield done;
  return "end " + done;
}
// The same in a plain function, with the `try` written out.
function plain(ids, user) {
  var out = 0;
  for (var i = 0; i < ids.length; i++) {
    try {
      var name = user ?? "";
      if (!api.check(name)) continue;
      api.approve({ id: ids[i], by: name });
      out++;
    } catch (e) { log.push("caught " + e.message); }
  }
  return out;
}
// And in an async one, awaiting in the loop.
async function waits(ids, user) {
  var out = [];
  for (var id of ids) {
    try {
      var name = user ?? "";
      var ok = api.check(name);
      var r = await Promise.resolve(api.lookup(id));
      out.push((r?.owner ?? "nobody") + (ok ? "+" : "-"));
      if (id === "bad") throw new Error("await " + id);
    } catch (e) { out.push(e.message); }
  }
  return out.join(",");
}
function settle(p) { return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); }); }
settle(drive(bulk(["a", "none", "own"], null, null)))
  .then(function () { return settle(drive(bulk(["a", "none", "own"], "u", null))); })
  .then(function () { return settle(drive(bulk(["a", "own"], "u", { id: "basic" }))); })
  .then(function () { return settle(drive(bulk(["a", "bad"], "u", null))); })
  .then(function () { log.push(plain(["a", "bad"], null), plain(["a", "bad"], "u")); })
  .then(function () { return settle(waits(["a", "own", "bad"], null)); })
  .then(function () { return settle(waits(["none"], "u")); })
  .then(function () { print(log.join("\n")); });
