// An `await` inside a `finally` that holds a `try`/`finally` of its own: the
// inner `try` is left on the normal way and by a throw, and each says which in
// a flag the code after it reads. The throw's must not be written over, or the
// error is lost and the function finishes normally.
async function nested(c, p, log){ try { log(await p(1)); } finally { try { if (c) await p(2); } finally { log("in"); } } }
async function rethrow(c, p, log, bad){ try { try { log(await p(1)); } finally { try { if (c) await p(2); } finally { if (bad) throw new Error("bad"); } } } finally { log("end"); } }
// Babel's `for await`.
async function each(it, log){
  var step, open = false, failed = false, err;
  try { for (; open = !(step = await it.next()).done; open = false) { log(await step.value); } }
  catch (e) { failed = true; err = e; }
  finally { try { if (open && it.return != null) await it.return(); } finally { if (failed) throw err; } }
}
function source(n, bad){ var i = 0; return { next: function(){ i++; if (i === bad) return Promise.reject(new Error("next" + i)); return Promise.resolve({ done: i > n, value: i }); }, return: function(){ print("closed"); return Promise.resolve({}); } }; }
async function run(name, f){ var out = []; try { await f(function(x){ out.push(x); }); out.push("ok"); } catch (e) { out.push("threw " + e.message); } print(name, out.join(",")); }
async function main(){
  for (var c of [false, true]) for (var fail of [0, 1, 2]) {
    var p = async function(n){ if (n === fail) throw new Error("E" + n); return "v" + n; };
    await run("nested " + c + " " + fail, function(log){ return nested(c, p, log); });
    for (var bad of [false, true]) await run("rethrow " + c + " " + fail + " " + bad, function(log){ return rethrow(c, p, log, bad); });
  }
  await run("each", function(log){ return each(source(2, 0), log); });
  await run("each next", function(log){ return each(source(3, 2), log); });
  await run("each body", function(log){ return each(source(3, 0), function(x){ log(x); if (x === 2) throw new Error("body"); }); });
}
main();
