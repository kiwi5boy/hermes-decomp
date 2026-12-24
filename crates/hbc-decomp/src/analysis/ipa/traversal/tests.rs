use super::*;

fn role(name: &str) -> Option<ParamHint> {
    Some(ParamHint::new(name, ParamSource::CallbackRole))
}

#[test]
fn test_callback_param_hints_map() {
    let hints = callback_param_hints("map").unwrap();
    assert_eq!(hints[0], role("item"));
    assert_eq!(hints[1], role("index"));
}

#[test]
fn test_callback_param_hints_reduce() {
    let hints = callback_param_hints("reduce").unwrap();
    assert_eq!(hints.len(), 3);
    assert_eq!(hints[0], role("acc"));
    assert_eq!(hints[1], role("item"));
}

#[test]
fn test_callback_param_hints_then_catch() {
    let then = callback_param_hints("then").unwrap();
    assert_eq!(then[0], role("result"));

    let catch = callback_param_hints("catch").unwrap();
    assert_eq!(catch[0], role("error"));
}

#[test]
fn test_callback_param_hints_sort() {
    let hints = callback_param_hints("sort").unwrap();
    assert_eq!(hints[0], role("a"));
    assert_eq!(hints[1], role("b"));
}

#[test]
fn test_callback_param_hints_unknown() {
    assert!(callback_param_hints("unknownMethod").is_none());
}

#[test]
fn test_callback_param_hints_event_listener() {
    let hints = callback_param_hints("addEventListener").unwrap();
    assert_eq!(hints[0], role("event"));
}
