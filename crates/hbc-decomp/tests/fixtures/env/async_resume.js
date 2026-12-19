// Resume values hermesc keeps in a register it also fills another way (the
// copy sits in the resume protocol, above the `.return` test), a machine with
// enough labels for a jump table instead of a chain of tests, with a `try`,
// and bodies that complete at once.
var log = [];
function get(v) { return Promise.resolve(v); }
async function orAwait(opts) {
  var dev = opts.dev || await get("fetched");
  var obj = { xml: await get("<x/>") };
  var pick = opts.f ? opts.f() : await get("picked");
  return dev + "," + obj.xml + "," + pick;
}
async function many(n) {
  var total = 0;
  total += await get(1);
  total += await get(2);
  total += await get(3);
  try {
    if (n > 1) throw new Error("boom" + n);
    total += await get(4);
  } catch (e) {
    total += 100;
    log.push(e.message);
  }
  total += await get(5);
  total += await get(6);
  total += await get(7);
  total += await get(8);
  total += await get(9);
  total += await get(10);
  return total;
}
var atOnce = async function () { return false; };
var atOnceObj = async function () { return { a: 1 }; };
orAwait({ dev: "" })
  .then(function (v) { log.push(v); return orAwait({ dev: "given", f: function () { return "called"; } }); })
  .then(function (v) { log.push(v); return many(0); })
  .then(function (v) { log.push(v); return many(2); })
  .then(function (v) { log.push(v); return atOnce(); })
  .then(function (v) { log.push(v); return atOnceObj(); })
  .then(function (v) { log.push(JSON.stringify(v)); print(log.join(" ")); });
