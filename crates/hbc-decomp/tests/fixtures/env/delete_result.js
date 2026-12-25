// `delete` is an expression: its result, false for a property that cannot go
// (non-strict code), is read here by a return, a branch, a loop and a catch.
// Printed as a statement alone, each reader found the register's older value.
function show(...parts) {
  print(parts.join(" "));
}
function fixed() {
  return Object.defineProperty({ a: 1 }, "k", { value: 2 });
}

// lodash's hashDelete and baseUnset.
function hashDelete(hash, key) {
  const result = hash.has(key) && delete hash.data[key];
  hash.size -= result ? 1 : 0;
  return result;
}
function hash(data) {
  return { data, size: 2, has: (k) => k in data };
}
const plain = hash({ a: 1, k: 2 });
const locked = hash(fixed());
show("hash", hashDelete(plain, "k"), hashDelete(plain, "z"), plain.size);
show("locked", hashDelete(locked, "k"), hashDelete(locked, "a"), locked.size);

function baseUnset(object, key) {
  return object == null || delete object[key];
}
show("unset", baseUnset(null, "k"), baseUnset(fixed(), "k"), baseUnset({}, "k"));

// By a fixed name, straight into a return.
function byName(route) {
  return delete route.k;
}
show("name", byName(fixed()), byName({ k: 1 }));

// By a branch.
function branch(object) {
  if (delete object.k) return "gone " + Object.keys(object);
  return "kept " + object.k;
}
show("branch", branch(fixed()), branch({ k: 1, z: 2 }));

// The value read before the `delete` stays before it, and the other way round.
function order(object) {
  const before = object.k;
  const done = delete object.k;
  return [before, done, object.k, "k" in object];
}
show("order", order({ k: 1 }), order(fixed()));

// In a loop, and read after an exception.
function count(objects) {
  let n = 0;
  for (const o of objects) n += delete o.k ? 1 : 10;
  return n;
}
show("count", count([{ k: 1 }, fixed(), {}]));
function caught(object, then) {
  let done = "none";
  try {
    done = delete object.k;
    then();
  } catch (e) {
    return "caught " + done;
  }
  return done;
}
function boom() {
  throw new Error("boom");
}
show("caught", caught({ k: 1 }, boom), caught(fixed(), boom), caught({}, () => 0));

// A result nothing reads stays a statement.
function unread(object) {
  delete object.k;
  delete object["z"];
  return Object.keys(object).length;
}
show("unread", unread({ k: 1, z: 2, y: 3 }));
