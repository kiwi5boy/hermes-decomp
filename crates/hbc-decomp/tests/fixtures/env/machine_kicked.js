// An async function with a default parameter: its wrapper steps the machine once
// before handing it over. And a `for await` lowered by Babel, whose `finally`
// holds an awaiting `try`: a throw out of that must not run the `finally` again.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
function source(items, bad, badReturn) {
  var i = 0;
  return {
    next: async function () {
      if (i === items.length && bad) throw new Error("next");
      return { value: items[i], done: i++ >= items.length };
    },
    return: async function () {
      log.push("return");
      if (badReturn) throw new Error("ret");
    }
  };
}
async function kicked(a, b, opts = {}) {
  try { log.push(a + (await wait(b, opts.bad))); } finally { if (b) log.push("f " + (await wait("c", false))); }
  return "k";
}
async function each(items, bad, stop, opts = {}) {
  var normal = false, broke = false, error, iter, step;
  try {
    iter = source(items, bad, opts.badReturn);
    for (; (normal = !(step = await iter.next()).done); normal = false) {
      var value = step.value;
      if (value === stop) throw new Error("stop");
      log.push("saw " + (await wait(value, false)));
    }
  } catch (e) {
    broke = true;
    error = e;
  } finally {
    try {
      if (normal && iter.return != null) await iter.return();
    } finally {
      if (broke) throw error;
    }
  }
  return "end";
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); });
}
settle(kicked("a", "b"))
  .then(function () { return settle(kicked("a", "b", { bad: true })); })
  .then(function () { return settle(each(["x", "y"], false, "z")); })
  .then(function () { return settle(each(["x", "y"], true, "z")); })
  .then(function () { return settle(each(["x", "y"], false, "y")); })
  .then(function () { return settle(each(["x", "y"], false, "y", { badReturn: true })); })
  .then(function () { print(log.join(" ")); });
