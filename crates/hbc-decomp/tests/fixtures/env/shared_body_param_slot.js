// versions: 98 99
// A shared body read under the creator's parameter (S3_PARKED_ENV_PLAN.md S3.3): hermesc
// inlines `mergeVoiceState` into the `reduce` callback, and both create the one compiled
// inner function on scopes of their own. The callback fills its scope from its parameter,
// which render prints as one binding; the body's copy there must read that parameter,
// not `mergeVoiceState`'s `vs` (Discord's VoiceStateStore printed an undeclared `item10010`).
(function () {
  var store = {};
  function Rec(o) { this.channelId = o.channelId; this.userId = o.userId; }
  Rec.prototype.merge = function (o) { return new Rec(o); };
  var updateVoiceState = [function (guildId, userId, fn) {
    var key = guildId + ":" + userId;
    var prev = store[key];
    var next = fn(prev);
    store[key] = next;
    return [prev !== next, prev, next];
  }][0];
  function mergeVoiceState(guildId, vs) {
    return updateVoiceState(guildId, vs.userId, function (merge) {
      if (null == vs.channelId) return null;
      var obj = { channelId: vs.channelId, deaf: vs.deaf, userId: vs.userId };
      return null != merge ? merge.merge(obj) : new Rec(obj);
    });
  }
  var handlers = {
    VOICE_STATE_UPDATES: function handleVoiceStateUpdates(a) {
      return a.voiceStates.reduce(function (acc, vs) {
        var r = mergeVoiceState(vs.guildId, vs);
        var changed = r[0];
        if (!changed) return acc;
        return true;
      }, false);
    },
    CONNECTION_OPEN: function handleConnectionOpen(a) {
      var n = 0;
      for (const vs of a.voiceStates) {
        var first = mergeVoiceState(a.guildId, vs)[0];
        if (first) n++;
      }
      return n;
    }
  };
  globalThis.keep = mergeVoiceState;
  print(handlers.CONNECTION_OPEN({ guildId: "g", voiceStates: [{ userId: 1, channelId: "c" }, { userId: 2, channelId: null }] }),
        handlers.VOICE_STATE_UPDATES({ voiceStates: [{ guildId: "g", userId: 1, channelId: "d", deaf: true }] }),
        JSON.stringify(store));
})();
