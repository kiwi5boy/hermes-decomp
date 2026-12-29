// React's compiler: a hook fills a cache of its caller's, and hermesc inlines it into
// callers that have a cache of their own already.
(function () {
  const caches = [];
  const React = { c: (n) => { const a = new Array(n).fill("empty"); caches.push(a); return a; } };
  let archived = true;
  const room = { useIsArchived: () => archived };
  const useShallow = (f) => (x) => f(x);
  function useTouchable() {
    const $ = React.c(2);
    const isArchived = room.useIsArchived();
    let t0;
    if ($[0] !== isArchived) {
      t0 = (item) => {
        let ok = !isArchived;
        if (ok) ok = item.t !== "call";
        return { tappable: ok, name: item.name };
      };
      $[0] = isArchived;
      $[1] = t0;
    } else {
      t0 = $[1];
    }
    return useShallow(t0);
  }
  function Message(props) {
    const $ = React.c(4);
    let head;
    if ($[0] !== props.a) { head = "head " + props.a; $[0] = props.a; $[1] = head; } else head = $[1];
    const touch = useTouchable();
    const r = touch(props);
    return head + "/" + r.tappable + "/" + r.name + "/" + $[1];
  }
  function Other(props) {
    const $ = React.c(3);
    $[0] = "other";
    $[1] = props.name;
    const touch = useTouchable();
    return touch(props).name + $[0] + $[1] + touch(props).tappable;
  }
  print(Message({ a: 1, name: "n", t: "call" }));
  archived = false;
  print(Message({ a: 2, name: "m", t: "text" }));
  print(Other({ name: "o", t: "text" }));
  print(useTouchable()({ name: "p", t: "call" }).tappable);
  print(caches.map((c) => c.map((x) => typeof x === "function" ? "fn" : String(x)).join(",")).join(";"));
  globalThis.keep = [Message, Other, useTouchable];
})();
