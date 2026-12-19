// Tests of one condition that reach a shared block from several places, with
// loads between them (React's commitRootWhenReady, updateDeferredValueImpl,
// React Native's computeBlankness).
function scan(cells, first, last) {
  let f = cells[first];
  while (first <= last && (!f || !f.isMounted)) { f = cells[first]; first++; }
  return first + ":" + (f ? f.id : "none");
}
const log = [];
function commit(a, flags) {
  let r = "plain";
  if (a || flags & 8192 || (flags & 16785408) === 16785408) { log.push("s" + flags); r = "suspensey"; }
  log.push(r);
  return r;
}
function deferred(l, w) {
  if ((l & 106) === 0 || (l & 1073741824 && !(w & 261930))) { log.push("now"); return "now"; }
  log.push("later");
  return "later";
}
const cells = [{ id: 0, isMounted: false }, null, { id: 2, isMounted: true }, { id: 3, isMounted: true }];
print(scan(cells, 0, 3), scan(cells, 1, 3), scan(cells, 2, 3), scan(cells, 3, 1), scan([null, null], 0, 1));
print(commit(true, 0), commit(false, 8192), commit(false, 16785408), commit(false, 0), commit(false, 16777216));
print(deferred(0, 0), deferred(2, 0), deferred(1073741824, 0), deferred(1073741826, 0), deferred(1073741826, 2), deferred(1073741826, 262144));
print(log.join(" "));
