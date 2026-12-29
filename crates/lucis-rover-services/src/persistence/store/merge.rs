//! Three-way merge of JSON values, for configuration that more than one process saves.

use serde_json::{Map, Value};

/// Combines this process's edits (`mine`, against the `base` it loaded) with the file another
/// process saved meanwhile (`theirs`). A value only one side changed takes that side; objects are
/// merged key by key; a value both sides changed takes `mine`, the save being made now.
pub(super) fn merge3(base: &Value, mine: &Value, theirs: &Value) -> Value {
    if mine == base {
        return theirs.clone();
    }
    if theirs == base || theirs == mine {
        return mine.clone();
    }
    match (base, mine, theirs) {
        (Value::Object(base), Value::Object(mine), Value::Object(theirs)) => {
            let mut merged = Map::new();
            for key in mine
                .keys()
                .chain(theirs.keys().filter(|k| !mine.contains_key(*k)))
            {
                let side = |map: &Map<String, Value>| map.get(key).cloned();
                let value = match (base.get(key), side(mine), side(theirs)) {
                    // Removed on one side and untouched on the other: stays removed.
                    (Some(b), None, Some(t)) if &t == b => None,
                    (Some(b), Some(m), None) if &m == b => None,
                    (b, Some(m), Some(t)) => Some(merge3(b.unwrap_or(&Value::Null), &m, &t)),
                    (_, m, t) => m.or(t),
                };
                if let Some(value) = value {
                    merged.insert(key.clone(), value);
                }
            }
            Value::Object(merged)
        }
        _ => mine.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::merge3;
    use serde_json::json;

    #[test]
    fn each_side_keeps_the_keys_only_it_changed() {
        let base = json!({"theme": "dark", "zoom": 1, "nested": {"a": 1, "b": 1}});
        let mine = json!({"theme": "light", "zoom": 1, "nested": {"a": 2, "b": 1}});
        let theirs = json!({"theme": "dark", "zoom": 2, "nested": {"a": 1, "b": 3}});
        assert_eq!(
            merge3(&base, &mine, &theirs),
            json!({"theme": "light", "zoom": 2, "nested": {"a": 2, "b": 3}})
        );
    }

    #[test]
    fn the_same_key_changed_on_both_sides_takes_this_save() {
        let base = json!({"zoom": 1});
        assert_eq!(
            merge3(&base, &json!({"zoom": 2}), &json!({"zoom": 3})),
            json!({"zoom": 2})
        );
    }

    #[test]
    fn untouched_values_follow_the_file_and_lists_are_taken_whole() {
        let base = json!({"recent": ["a"], "tabs": ["x"]});
        let mine = json!({"recent": ["a"], "tabs": ["x", "y"]});
        let theirs = json!({"recent": ["b", "a"], "tabs": ["z"]});
        assert_eq!(
            merge3(&base, &mine, &theirs),
            json!({"recent": ["b", "a"], "tabs": ["x", "y"]})
        );
    }

    #[test]
    fn additions_and_removals_on_either_side_are_kept() {
        let base = json!({"keep": 1, "gone_here": 1, "gone_there": 1});
        let mine = json!({"keep": 1, "gone_there": 1, "added_here": 1});
        let theirs = json!({"keep": 1, "gone_here": 1, "added_there": 2});
        assert_eq!(
            merge3(&base, &mine, &theirs),
            json!({"keep": 1, "added_here": 1, "added_there": 2})
        );
    }
}
