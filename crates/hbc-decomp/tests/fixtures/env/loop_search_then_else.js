// React's `handleError`: inside a `try` in a loop, a search up a list that sets its result
// where it finds one, and to null after the loop where it does not; then a test of it.
// Status 2.34.4 printed the test inside the loop, and nothing on the way that finds none.
var log = [], current = null, exit = 0;
function complete(node) { log.push("complete " + node.name); current = null; }
function ping(value, lanes) { log.push("ping " + lanes); }
function handle(root, thrown, lanes) {
  do {
    var node = current;
    try {
      log.push("reset");
      if (node === null || node.up === null) {
        exit = 1;
        current = null;
        break;
      }
      a: {
        var up = node.up, value = thrown;
        node.flags |= 32768;
        if (value !== null && typeof value === "object" && typeof value.then === "function") {
          var wakeable = value, source = node, tag = source.tag;
          if ((source.mode & 1) === 0 && (tag === 0 || tag === 11 || tag === 15)) {
            var other = source.alternate;
            if (other) source.state = other.state;
            else source.state = null;
          }
          b: {
            var at = up;
            do {
              var is;
              if ((is = at.tag === 13)) {
                var state = at.state;
                is = state !== null ? (state.dry !== null ? true : false) : true;
              }
              if (is) {
                var found = at;
                break b;
              }
              at = at.up;
            } while (at !== null);
            found = null;
          }
          if (found !== null) {
            found.flags &= -257;
            var to = found;
            if ((to.mode & 1) === 0)
              if (to === up) to.flags |= 65536;
              else {
                to.flags |= 128;
                source.flags |= 131072;
                if (source.tag === 1) source.tag = 17;
              }
            else to.flags |= 65536;
            if (found.mode & 1) ping(wakeable, lanes);
            var queue = found.queue;
            if (queue === null) found.queue = [wakeable.name];
            else queue.push(wakeable.name);
            log.push("found " + found.name + " " + found.flags + " " + found.queue.join());
            break a;
          } else {
            if ((lanes & 1) === 0) {
              ping(wakeable, lanes);
              log.push("delay");
              break a;
            }
            value = Error("suspended");
          }
        }
        log.push("error " + (value && value.message));
        var top = up;
        do {
          if (top.tag === 3) {
            top.flags |= 65536;
            log.push("root " + top.name);
            break a;
          }
          top = top.up;
        } while (top !== null);
      }
      complete(node);
    } catch (again) {
      thrown = again;
      log.push("again");
      if (current === node && node !== null) current = node = node.up;
      else node = current;
      continue;
    }
    break;
  } while (true);
}
function tree(tags, mode) {
  var up = null, all = [];
  for (var i = 0; i < tags.length; i++) {
    up = { name: "n" + i, tag: tags[i], mode: mode, flags: 0, up: up, state: null, queue: null, alternate: null };
    all.push(up);
  }
  return up;
}
function run(tags, mode, thrown, lanes) {
  log = [];
  current = tree(tags, mode);
  handle(null, thrown, lanes);
  print(log.join("; "));
}
var wait = { name: "w", then: function () {} };
run([3, 13, 1], 1, wait, 2);
run([3, 13, 5, 1], 0, wait, 1);
run([3, 5, 1], 1, wait, 2);
run([3, 5, 1], 1, wait, 1);
run([3, 5, 0], 0, Error("plain"), 1);
run([3], 0, wait, 1);
