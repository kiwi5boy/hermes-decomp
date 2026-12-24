// versions: 98 99
// A parameter's name against the body's own (BINDING_MODEL.md §9). `invoke`'s parameter is
// named after the key it is stored under, `event`, and the local that saves the old value
// after the member it reads, `event` too: `event = world.event; world.event = event` lost
// the argument (React Native's `EventTarget`). `merge` is called with a for-of variable
// nothing named and reads `userId` off it; neither is its parameter's name.
// Two parameters given one name need a call the analysis resolves: ipa/tests.rs has that.
(function () {
  // Each function through an array, so hermesc keeps it a function of its own.
  var world = { event: "none" };
  var log = [];
  var invoke = [function invoke(callback, current) {
    var saved = world.event;
    world.event = current;
    log.push(callback(world.event) + "<" + saved);
    world.event = saved;
    return world.event + "/" + current;
  }][0];
  var update = [function update(guildId, userId) {
    return { guildId: guildId, userId: userId };
  }][0];
  var merge = [function merge(guildId, state) {
    var made = update(guildId, state.userId);
    return made.guildId + ":" + made.userId + ":" + state.channelId;
  }][0];
  var all = [function all(guild, states) {
    var out = [];
    for (var state of states) out.push(merge(guild, state));
    return out.join();
  }][0];
  print(invoke(function (e) { return "saw " + e; }, "click"), log.join(), world.event);
  print(all("g", [{ userId: 1, channelId: 2 }, { userId: 3, channelId: 4 }]));
})();
