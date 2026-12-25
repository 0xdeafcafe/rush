//! What a browser is sent of a conversation, asked with ?slim=1: each event
//! without what no screen of the app draws. An agent's own record of a call
//! (Raw) says again what the call and its output do, and a picture an agent
//! looked at is megabytes. Rust-only.

use serde_json::Value;

/// An event as the wire has it, without that. As it was when there's none
/// of it, or it isn't one.
pub(crate) fn slim(data: Vec<u8>) -> Vec<u8> {
    let has = |k: &[u8]| memchr::memmem::find(&data, k).is_some();
    if !has(b"\"Raw\":") && !has(b"\"Data\":") && !has(b"\"Stdout\":") {
        return data;
    }
    let Ok(mut v) = serde_json::from_slice::<Value>(&data) else {
        return data;
    };
    let Some(e) = v.get_mut("e") else {
        return data;
    };
    // What a call was given is told whole, whatever its fields are called.
    call(e.get_mut("Call"));
    pictures(e.get_mut("Images"));
    for p in e
        .get_mut("Parts")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        call(p.get_mut("Call"));
        picture(p.get_mut("Image"));
        if let Some(o) = p.get_mut("Output").and_then(Value::as_object_mut) {
            o.remove("Raw");
            if o.get("Stdout").is_some_and(|s| Some(s) == o.get("Text")) {
                o.remove("Stdout");
            }
            pictures(o.get_mut("Images"));
        }
    }
    serde_json::to_vec(&v).unwrap_or(data)
}

fn call(c: Option<&mut Value>) {
    if let Some(c) = c.and_then(Value::as_object_mut) {
        c.remove("Raw");
    }
}

fn picture(p: Option<&mut Value>) {
    if let Some(p) = p.and_then(Value::as_object_mut) {
        p.remove("Data");
    }
}

fn pictures(l: Option<&mut Value>) {
    for p in l.and_then(Value::as_array_mut).into_iter().flatten() {
        picture(Some(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn leaves_out_what_no_screen_draws() {
        let input = json!({"Command": "ls", "Raw": "mine"});
        for (name, was, want) in [
            (
                "a call and its output",
                json!({"t":"message","e":{"Role":"user","Parts":[
                    {"Kind":2,"Call":{"ID":"a","Input":input,"Raw":{"command":"ls"}}},
                    {"Kind":3,"Output":{"CallID":"a","Text":"x","Stdout":"x","Raw":{"stdout":"x"}}},
                    {"Kind":3,"Output":{"CallID":"b","Text":"","Stdout":"y","Raw":null}}]}}),
                json!({"t":"message","e":{"Role":"user","Parts":[
                    {"Kind":2,"Call":{"ID":"a","Input":input}},
                    {"Kind":3,"Output":{"CallID":"a","Text":"x"}},
                    {"Kind":3,"Output":{"CallID":"b","Text":"","Stdout":"y"}}]}}),
            ),
            (
                "pictures keep their place",
                json!({"t":"sent","e":{"Text":"see","Images":[{"MediaType":"image/png","Data":"AAAA"}]}}),
                json!({"t":"sent","e":{"Text":"see","Images":[{"MediaType":"image/png"}]}}),
            ),
            (
                "words about it are words",
                json!({"t":"message","e":{"Parts":[{"Kind":0,"Text":"\"Raw\":1"}]}}),
                json!({"t":"message","e":{"Parts":[{"Kind":0,"Text":"\"Raw\":1"}]}}),
            ),
        ] {
            let got = slim(serde_json::to_vec(&was).unwrap());
            assert_eq!(
                serde_json::from_slice::<Value>(&got).unwrap(),
                want,
                "{name}"
            );
        }
        assert_eq!(slim(b"not \"Raw\": json".to_vec()), b"not \"Raw\": json");
    }
}
