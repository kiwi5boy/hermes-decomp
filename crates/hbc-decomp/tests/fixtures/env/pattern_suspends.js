// versions: 96 98 99
// A default in an array pattern that does something, its element read or not.
function* first() { const [a = yield 1, b] = [undefined, 2]; return [a, b]; }
function* unread() { const [a = yield 1, b] = [undefined, 2]; return b; }
function* given() { const [a = yield 1, b = yield 2] = [3]; return [a, b]; }
let calls = 0;
function count() { return ++calls; }
function called(list) { const [a = count(), b] = list; return b; }
for (const make of [first, unread, given]) {
  const g = make(), out = [];
  for (let i = 0; i < 4; i++) out.push(g.next("s" + i));
  print(JSON.stringify(out));
}
print(called([undefined, 4]), called([1, 5]), calls);
