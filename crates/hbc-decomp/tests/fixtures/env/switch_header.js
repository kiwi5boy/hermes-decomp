// versions: 96 98 99
// A loop whose first test is a `switch`, with code after the `switch` that most cases
// reach (React's `unwindUnitOfWork`, SheetJS's record readers).
(function (global) {
  var depth = 0;
  function timed(node) {
    if (node.mode & 2) for (var c = node.child, t = node.time; c; c = c.sibling) { t += c.time; node.time = t; }
  }
  function step(node, log) {
    var flags;
    switch (node.tag) {
      case 1:
        flags = node.flags;
        if (flags & 4) { node.flags = flags & -5 | 32; timed(node); return node; }
        return null;
      case 2: return null;
      case 3:
        log.push("host " + node.name); depth--;
        flags = node.flags;
        return (flags & 8) !== 0 && (flags & 64) === 0 ? (node.flags = flags & -9, node) : null;
      case 5: log.push("pop " + node.name); return null;
      case 13:
        log.push("boundary");
        if (node.state !== null && node.state.open !== null) {
          if (node.other === null) throw new Error("no other " + node.name);
          log.push("reset");
        }
        flags = node.flags;
        return flags & 16 ? (node.flags = flags & -17, timed(node), node) : null;
      case 10: log.push("context " + node.name); return null;
      case 4: log.push("portal"); return null;
      case 19: log.push("list " + node.name); return null;
      case 24: log.push("cache " + depth); return null;
      case 26: case 27: log.push("resource " + node.name); return null;
      case 31: if (node.other === 0) throw new Error("first"); return node.flags & 4 ? node : null;
      case 22: case 23:
        if (node.other !== null) log.push("other");
        return node.flags & 4 ? node : null;
      default: return null;
    }
  }
  global.unwind = function (node, log, skip) {
    do {
      var next = step(node, log);
      if (next !== null) { next.flags &= 63; return "resume " + next.name + " " + next.flags + " " + next.time; }
      timed(node);
      var up = node.up;
      if (up !== null) { up.lost = true; log.push("up from " + node.name); }
      if (!skip && node.next) return "sibling " + node.next;
      node = up;
    } while (node !== null);
    return "end";
  };
  function chain(list) {
    var up = null, n = null;
    list.forEach(function (e, i) { n = { tag: e[0], flags: e[1], name: "n" + i, up: up, mode: 2, time: i, child: { time: 3, sibling: { time: 4, sibling: null } }, state: i % 2 ? { open: 1 } : null, other: i }; up = n; });
    return n;
  }
  function run(list) { var log = []; print(global.unwind(chain(list), log, true), log.join(",")); }
  run([[3, 8], [2, 0], [5, 0], [10, 0]]);
  run([[2, 0], [2, 0], [7, 0]]);
  run([[1, 7], [13, 0], [2, 0]]);
  run([[22, 4], [1, 0], [23, 0]]);
  run([[3, 0], [13, 16]]);
  run([[2, 0], [31, 4], [24, 0], [27, 0], [19, 0], [4, 0]]);
})(typeof globalThis !== "undefined" ? globalThis : this);
