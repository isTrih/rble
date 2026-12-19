//! Subscribe to account.registered and grant profile + key_value.
//! config.xp defaults to 10. Set to a positive integer up to 100.
use rble_plugin::{Call, Hook, Value, emit, export, json};
fn handle(call: Call) -> Value {
    let xp = call.config.get("xp").map_or(Some(10), Value::as_u64);
    let Some(xp @ 1..=100) = xp else {
        return json!({"allow":false});
    };
    if call.hook == Hook::Event
        && call.data["type"] == "account.registered"
        && call.context["profile"].is_object()
    {
        let count = call.context["kv"]["welcomed"].as_u64().unwrap_or_default();
        emit(json!({"op":"reward","xp":xp}));
        emit(json!({"op":"kv","key":"welcomed","value":count.saturating_add(1)}));
    }
    Value::Null
}
export!(handle);
