//! One before_message_send hook with read_text in explicitly selected rooms.
//! Block a configured literal marker, including in a topic title or a card.
use rble_plugin::{Call, Hook, Value, export, json};
fn handle(call: Call) -> Value {
    let Some(phrase) = call.config["blocked"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64)
    else {
        return json!({"allow":false});
    };
    match call.hook {
        Hook::BeforeMessageSend => {
            let allowed = ["text", "title", "card"].iter().all(|key| {
                let value = &call.data[*key];
                match value.as_str() {
                    Some(text) => !text.contains(phrase),
                    None => value.is_null() || !value.to_string().contains(phrase),
                }
            });
            json!({"allow":allowed})
        }
        _ => Value::Null,
    }
}
export!(handle);
