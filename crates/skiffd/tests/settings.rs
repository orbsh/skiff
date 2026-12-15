//! A setting override is config, not a note about config: writing one moves `/config` and every
//! reader on the spot, survives a daemon restart, and `/setting_reset` puts the file's value back.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result
)]

use serde_json::{Value, json};
use skiff_store::SkiffStore;
use skiffd::verbs::Verbs;

fn base() -> Value {
    json!({
        "hintOpacity": 0.8,
        "thumbnails": false,
        "consoleBg": "#111111",
        "stripWidth": 4
    })
}

fn call(verbs: &mut Verbs, request: Value) -> Value {
    let answer = verbs.dispatch(&request.to_string());
    serde_json::from_str(&answer).expect("an answer is JSON")
}

fn in_force(verbs: &mut Verbs, key: &str) -> Value {
    let config = call(verbs, json!({ "verb": "/config" }));
    config["config"][key].clone()
}

fn row_of(verbs: &mut Verbs, key: &str) -> Value {
    let listed = call(verbs, json!({ "verb": "/setting_ls" }));
    listed["settings"]
        .as_array()
        .expect("settings")
        .iter()
        .find(|r| r["key"] == json!(key))
        .cloned()
        .expect("a row for the key")
}

#[test]
fn a_override_moves_the_config_at_once_and_survives_a_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    {
        let store = SkiffStore::open(dir.path()).expect("store");
        let mut verbs = Verbs::new(store, base(), dir.path().to_path_buf());
        assert_eq!(in_force(&mut verbs, "hintOpacity"), json!(0.8));

        let answer = call(
            &mut verbs,
            json!({ "verb": "/setting_set", "key": "hintOpacity", "value": "0.5" }),
        );
        assert_eq!(answer["ok"], json!(true), "{answer}");
        assert_eq!(in_force(&mut verbs, "hintOpacity"), json!(0.5));
        let row = row_of(&mut verbs, "hintOpacity");
        assert_eq!(row["value"], json!("0.5"), "{row}");
        assert_eq!(row["override"], json!("0.5"), "{row}");
    }
    // The daemon comes back with the same file layers: the store row still decides the value.
    let store = SkiffStore::open(dir.path()).expect("store");
    let mut verbs = Verbs::new(store, base(), dir.path().to_path_buf());
    assert_eq!(in_force(&mut verbs, "hintOpacity"), json!(0.5));
}

#[test]
fn resetting_a_group_restores_the_file_value() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SkiffStore::open(dir.path()).expect("store");
    let mut verbs = Verbs::new(store, base(), dir.path().to_path_buf());
    call(
        &mut verbs,
        json!({ "verb": "/setting_set", "key": "hintOpacity", "value": "0.5" }),
    );
    call(
        &mut verbs,
        json!({ "verb": "/setting_set", "key": "thumbnails", "value": "true" }),
    );
    assert_eq!(in_force(&mut verbs, "thumbnails"), json!(true));

    let answer = call(&mut verbs, json!({ "verb": "/setting_reset", "group": "hint" }));
    assert_eq!(answer["ok"], json!(true), "{answer}");
    assert_eq!(in_force(&mut verbs, "hintOpacity"), json!(0.8));
    assert_eq!(row_of(&mut verbs, "hintOpacity")["override"], Value::Null);
    // Another group's override is untouched.
    assert_eq!(in_force(&mut verbs, "thumbnails"), json!(true));
}

#[test]
fn resetting_one_key_leaves_the_rest_of_its_group() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SkiffStore::open(dir.path()).expect("store");
    let mut verbs = Verbs::new(store, base(), dir.path().to_path_buf());
    call(
        &mut verbs,
        json!({ "verb": "/setting_set", "key": "hintOpacity", "value": "0.5" }),
    );
    call(
        &mut verbs,
        json!({ "verb": "/setting_set", "key": "hintTextUpper", "value": "true" }),
    );

    let answer = call(
        &mut verbs,
        json!({ "verb": "/setting_reset", "key": "hintOpacity" }),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    assert_eq!(in_force(&mut verbs, "hintOpacity"), json!(0.8));
    assert_eq!(row_of(&mut verbs, "hintOpacity")["override"], Value::Null);
    assert_eq!(row_of(&mut verbs, "hintTextUpper")["override"], json!("true"));
}
