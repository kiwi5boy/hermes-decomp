// The loop's variable is a register; `best`, which a closure reads, is a slot that
// took its name. Storing the one into the other each round lost the choice
// (Expensify's newest report action).
(function () {
  function newest(list, after) {
    "noinline";
    var best, seen = [];
    var show = function () { return best ? best.id + ":" + seen.join() : "none:" + seen.join(); };
    for (var item of list) {
      if (item.kind === "note") {
        if (item.at > after && !(best && best.at >= item.at)) best = item;
      }
      seen.push(item.id);
    }
    return show;
  }
  var rows = [{ id: "a", kind: "note", at: 3 }, { id: "b", kind: "note", at: 7 }, { id: "c", kind: "x", at: 9 }, { id: "d", kind: "note", at: 1 }];
  print(newest(rows, 0)());
  print(newest(rows, 8)());
})();
