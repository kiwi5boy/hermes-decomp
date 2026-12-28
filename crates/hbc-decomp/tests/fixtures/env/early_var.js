// A `var` that a closure reads before it is set: `undefined`, not an error.
function later(run, box) {
  var peek = function () { return size; };
  var first = run(peek);
  var size = box.size;
  return first + ":" + run(peek);
}
print(later(function (f) { return f(); }, { size: 7 }));
// Reached by name, through another closure.
function through(box, log) {
  function inner() { return typeof width + width; }
  function note() { log.push(inner()); if (log.length > 9) { log.push(note, inner); } }
  note();
  var width = box.width;
  note();
  log.keep = [note, inner];
  return log.join();
}
print(through({ width: 4 }, []));
// Set before any call: stays where it is.
function fine(box) {
  var w = box.w;
  return [1, 2].map(function (n) { return n * w; }).join();
}
print(fine({ w: 3 }));
// The closure given to the call that sets it runs later.
function subscribe(on) {
  var off = on(function () { return off(); });
  return off;
}
var saved;
var stop = subscribe(function (f) { saved = f; return function () { return 'off'; }; });
print(stop(), saved());
