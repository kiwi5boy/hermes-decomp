// What hermesc moves in front of a resumed machine's `.return` test: the store
// of the sent value into a slot a closure reads, and the flags set with it.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function sent(bad) {
  var got, done = false, late;
  var show = function () { return got + ":" + done + ":" + late; };
  try {
    got = await wait("a", false);
    done = true;
    late = await wait("b", bad);
    done = false;
    log.push(show());
  } catch (e) {
    log.push("catch " + show());
    late = await wait("c", false);
  } finally {
    log.push("fin " + show());
  }
  return show;
}
async function loop(items) {
  var last = null, count = 0;
  var see = function () { return last + "/" + count; };
  for (var i = 0; i < items.length; i++) {
    last = await wait(items[i], items[i] === "x");
    count = count + 1;
    if (last === "skip") continue;
    log.push(see());
  }
  return see();
}
function* plain() {
  var a, seen = false;
  var show = function () { return a + ":" + seen; };
  try {
    a = yield "first";
    seen = true;
    a = yield show();
    log.push(show());
  } finally {
    log.push("gen fin " + show());
  }
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + (typeof v === "function" ? v() : v)); },
    function (e) { log.push("caught:" + e.message); });
}
var g = plain();
log.push(g.next().value, g.next("one").value, String(g.next("two").done));
g = plain();
log.push(g.next().value, String(g.return("r").value));
g = plain();
log.push(g.next().value, g.next("one").value, String(g.return("s").value));
settle(sent(false))
  .then(function () { return settle(sent(true)); })
  .then(function () { return settle(loop(["p", "skip", "q"])); })
  .then(function () { return settle(loop(["p", "x"])); })
  .then(function () { print(log.join(" ")); });
