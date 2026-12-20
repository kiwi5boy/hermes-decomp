
// === Orphan Functions ===

function global() {
  async function fireSurveyAction(open, arg1) {
    const closure_0$2 = open;
    let closure_1 = arg1;
    const closure_0$3 = closure_0$2;
    let closure_1$2;
    const obj = { action_type: closure_0$2 };
    const tmp2 = closure_1;
    if (closure_1 != null) {
      obj.metadata = tmp2;
    }
    closure_1$2 = await post({ body: obj });
    closure_0.push(`${closure_0$3}->${closure_1$2.body.echoed}`);
    return closure_1$2;
  }
  function post(body) {
    const obj = { body: { echoed: body.body.action_type } };
    return Promise.resolve(obj);
  }
  let closure_0 = [];
  const promise = fireSurveyAction("open", null);
  promise.then(() => {
    globalThis.print(closure_0.join(" "));
  });
}
