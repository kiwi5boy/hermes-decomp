
// === Orphan Functions ===

function global() {
  async function fireSurveyAction(open, arg1) {
    const action_type = open;
    let closure_1 = arg1;
    const closure_0$3 = action_type;
    let closure_1$2;
    const obj = { action_type };
    if (closure_1 != null) {
      obj.metadata = closure_1;
    }
    closure_1$2 = await metadata({ body: obj });
    closure_0.push(`${closure_0$3}->${closure_1$2.body.echoed}`);
    return closure_1$2;
  }
  const metadata = function post(arg0) {
    const obj = { body: { echoed: arg0.body.action_type } };
    return Promise.resolve(obj);
  };
  let closure_0 = [];
  const promise = fireSurveyAction("open", null);
  promise.then(() => {
    globalThis.print(closure_0.join(" "));
  });
}
