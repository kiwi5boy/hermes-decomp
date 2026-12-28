// A property read whose value nothing uses: a getter runs, and a missing object throws.
let state = 0, seen = [];
function handler(e) { const { type, error } = e; state = 3; if (error == null) seen.push("no error"); }
function fail(a) { a.err.type; state = 4; }
function local(a) { let t = a.b.c; return 1; }
handler({ get type() { seen.push("type"); return 1; } });
try { fail({}); } catch (e) { seen.push(e instanceof TypeError); }
try { local({}); } catch (e) { seen.push(e instanceof TypeError); }
print(state, seen.join());
