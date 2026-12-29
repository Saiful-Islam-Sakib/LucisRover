//! Three-way merge of JSON values, for configuration that more than one process saves.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

/// Lists merged item by item instead of whole: where each list is (`""` for the whole file, or a
/// top-level field) and the item fields that identify an item, compared exactly; no fields means
/// the whole item is its identity.
pub type ItemKeys = &'static [(&'static str, &'static [&'static str])];

/// Combines this process's edits (`mine`, against the `base` it loaded) with the file another
/// process saved meanwhile (`theirs`). A value only one side changed takes that side; objects are
/// merged key by key; a value both sides changed takes `mine`, the save being made now. A list
/// named in `lists` is merged like an object keyed by item identity, in `mine`'s order followed
/// by `theirs`' additions; any other list is taken whole.
pub(super) fn merge3(base: &Value, mine: &Value, theirs: &Value, lists: ItemKeys) -> Value {
    merge_at(base, mine, theirs, lists, Some(""))
}

/// `at` is the position being merged (`""` the file, a field name at the top level), `None`
/// deeper down, where every list is taken whole.
fn merge_at(
    base: &Value,
    mine: &Value,
    theirs: &Value,
    lists: ItemKeys,
    at: Option<&str>,
) -> Value {
    if mine == base {
        return theirs.clone();
    }
    if theirs == base || theirs == mine {
        return mine.clone();
    }
    let key = at.and_then(|at| lists.iter().find(|(list, _)| *list == at).map(|(_, k)| *k));
    match (base, mine, theirs, key) {
        (Value::Object(b), Value::Object(m), Value::Object(t), _) => {
            fn fields(map: &Map<String, Value>) -> Vec<(String, &Value)> {
                map.iter().map(|(k, v)| (k.clone(), v)).collect()
            }
            let top = at == Some("");
            let merged = merge_entries(fields(b), fields(m), fields(t), |field, b, m, t| {
                merge_at(b, m, t, lists, top.then_some(field))
            });
            Value::Object(merged.into_iter().collect())
        }
        (Value::Array(b), Value::Array(m), Value::Array(t), Some(key)) => {
            fn items<'a>(list: &'a [Value], key: &[&str]) -> Option<Vec<(String, &'a Value)>> {
                list.iter()
                    .map(|item| Some((identity(item, key)?, item)))
                    .collect()
            }
            match (items(b, key), items(m, key), items(t, key)) {
                (Some(b), Some(m), Some(t)) => Value::Array(
                    merge_entries(b, m, t, |_, b, m, t| merge_at(b, m, t, lists, None))
                        .into_iter()
                        .map(|(_, item)| item)
                        .collect(),
                ),
                // An item without its identity: the list is taken whole.
                _ => mine.clone(),
            }
        }
        _ => mine.clone(),
    }
}

/// An item's identity: its key fields, or the whole item. `None` when a key field is missing.
fn identity(item: &Value, key: &[&str]) -> Option<String> {
    if key.is_empty() {
        return Some(item.to_string());
    }
    let fields = key.iter().map(|field| Some(item.get(field)?.to_string()));
    Some(fields.collect::<Option<Vec<_>>>()?.join("\0"))
}

fn index<'a>(entries: &[(String, &'a Value)]) -> HashMap<String, &'a Value> {
    let mut map = HashMap::new();
    for (key, value) in entries {
        map.entry(key.clone()).or_insert(*value);
    }
    map
}

/// Merges keyed entries: one added on either side is kept, one removed on a side where the other
/// left it untouched is removed, one both sides have is merged by `child`. Order: `mine`'s, then
/// `theirs`' additions. A key repeated on one side keeps its first entry.
fn merge_entries<'a>(
    base: Vec<(String, &'a Value)>,
    mine: Vec<(String, &'a Value)>,
    theirs: Vec<(String, &'a Value)>,
    child: impl Fn(&str, &Value, &Value, &Value) -> Value,
) -> Vec<(String, Value)> {
    let (base_map, mine_map, theirs_map) = (index(&base), index(&mine), index(&theirs));
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for (key, _) in mine.iter().chain(theirs.iter()) {
        if !seen.insert(key.as_str()) {
            continue;
        }
        let value = match (base_map.get(key), mine_map.get(key), theirs_map.get(key)) {
            // Removed on one side and untouched on the other: stays removed.
            (Some(b), None, Some(t)) if t == b => None,
            (Some(b), Some(m), None) if m == b => None,
            (b, Some(m), Some(t)) => Some(child(key, b.copied().unwrap_or(&Value::Null), m, t)),
            (_, m, t) => m.or(t).map(|value| (*value).clone()),
        };
        if let Some(value) = value {
            merged.push((key.clone(), value));
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::{ItemKeys, merge3};
    use serde_json::{Value, json};

    fn merge(base: &Value, mine: &Value, theirs: &Value) -> Value {
        merge3(base, mine, theirs, &[])
    }

    #[test]
    fn each_side_keeps_the_keys_only_it_changed() {
        let base = json!({"theme": "dark", "zoom": 1, "nested": {"a": 1, "b": 1}});
        let mine = json!({"theme": "light", "zoom": 1, "nested": {"a": 2, "b": 1}});
        let theirs = json!({"theme": "dark", "zoom": 2, "nested": {"a": 1, "b": 3}});
        assert_eq!(
            merge(&base, &mine, &theirs),
            json!({"theme": "light", "zoom": 2, "nested": {"a": 2, "b": 3}})
        );
    }

    #[test]
    fn the_same_key_changed_on_both_sides_takes_this_save() {
        let base = json!({"zoom": 1});
        assert_eq!(
            merge(&base, &json!({"zoom": 2}), &json!({"zoom": 3})),
            json!({"zoom": 2})
        );
    }

    #[test]
    fn untouched_values_follow_the_file_and_lists_are_taken_whole() {
        let base = json!({"recent": ["a"], "tabs": ["x"]});
        let mine = json!({"recent": ["a"], "tabs": ["x", "y"]});
        let theirs = json!({"recent": ["b", "a"], "tabs": ["z"]});
        assert_eq!(
            merge(&base, &mine, &theirs),
            json!({"recent": ["b", "a"], "tabs": ["x", "y"]})
        );
    }

    #[test]
    fn additions_and_removals_on_either_side_are_kept() {
        let base = json!({"keep": 1, "gone_here": 1, "gone_there": 1});
        let mine = json!({"keep": 1, "gone_there": 1, "added_here": 1});
        let theirs = json!({"keep": 1, "gone_here": 1, "added_there": 2});
        assert_eq!(
            merge(&base, &mine, &theirs),
            json!({"keep": 1, "added_here": 1, "added_there": 2})
        );
    }

    const ITEMS: ItemKeys = &[("items", &["path"])];

    fn items(list: &[(&str, i32)]) -> Value {
        let list: Vec<_> = list
            .iter()
            .map(|(path, n)| json!({"path": path, "n": n}))
            .collect();
        json!({"version": 1, "items": list})
    }

    fn merge_items(base: &[(&str, i32)], mine: &[(&str, i32)], theirs: &[(&str, i32)]) -> Value {
        merge3(&items(base), &items(mine), &items(theirs), ITEMS)
    }

    #[test]
    fn items_added_on_both_sides_are_all_kept_mine_first() {
        assert_eq!(
            merge_items(
                &[("a", 0)],
                &[("a", 0), ("mine", 0)],
                &[("a", 0), ("theirs", 0)]
            ),
            items(&[("a", 0), ("mine", 0), ("theirs", 0)])
        );
    }

    #[test]
    fn an_item_added_on_one_side_and_another_removed_on_the_other_are_both_applied() {
        assert_eq!(
            merge_items(
                &[("a", 0), ("b", 0)],
                &[("a", 0), ("b", 0), ("new", 0)],
                &[("b", 0)]
            ),
            items(&[("b", 0), ("new", 0)])
        );
    }

    #[test]
    fn items_removed_on_both_sides_stay_removed() {
        assert_eq!(
            merge_items(
                &[("a", 0), ("b", 0), ("c", 0)],
                &[("b", 0), ("c", 0)],
                &[("a", 0), ("c", 0)]
            ),
            items(&[("c", 0)])
        );
    }

    #[test]
    fn an_item_both_sides_changed_takes_this_save() {
        assert_eq!(
            merge_items(
                &[("a", 0), ("b", 0)],
                &[("a", 1), ("b", 0)],
                &[("a", 2), ("b", 3)]
            ),
            items(&[("a", 1), ("b", 3)])
        );
    }

    #[test]
    fn a_reorder_on_one_side_keeps_this_sides_order_then_their_additions() {
        let base = [("a", 0), ("b", 0), ("c", 0)];
        assert_eq!(
            merge_items(
                &base,
                &[("c", 0), ("a", 0), ("b", 0)],
                &[("a", 0), ("b", 0), ("c", 0), ("d", 0)]
            ),
            items(&[("c", 0), ("a", 0), ("b", 0), ("d", 0)])
        );
        // Their reorder alone, with nothing changed here, is taken as it is.
        assert_eq!(
            merge_items(&base, &base, &[("b", 0), ("a", 0), ("c", 0)]),
            items(&[("b", 0), ("a", 0), ("c", 0)])
        );
    }

    #[test]
    fn the_same_item_added_on_both_sides_is_kept_once() {
        assert_eq!(
            merge_items(
                &[],
                &[("C:\\Work", 0), ("x", 0)],
                &[("C:\\Work", 0), ("y", 0)]
            ),
            items(&[("C:\\Work", 0), ("x", 0), ("y", 0)])
        );
    }

    #[test]
    fn without_key_fields_the_whole_item_is_its_identity() {
        const SEARCHES: ItemKeys = &[("", &[])];
        let base = json!([{"q": "a", "in": "C:"}]);
        let mine = json!([{"q": "a", "in": "C:"}, {"q": "a", "in": "D:"}]);
        let theirs = json!([{"q": "b", "in": "C:"}]);
        assert_eq!(
            merge3(&base, &mine, &theirs, SEARCHES),
            json!([{"q": "a", "in": "D:"}, {"q": "b", "in": "C:"}])
        );
    }

    #[test]
    fn lists_not_named_and_items_without_their_key_are_taken_whole() {
        let base = json!({"items": [{"path": "a"}], "other": [{"path": "a"}]});
        let mine = json!({"items": [{"path": "a"}, {"name": "no path"}], "other": [{"path": "m"}]});
        let theirs = json!({"items": [{"path": "a"}, {"path": "t"}], "other": [{"path": "t"}]});
        assert_eq!(merge3(&base, &mine, &theirs, ITEMS), mine);
    }

    #[test]
    fn a_whole_file_list_with_a_compound_key_merges_by_all_its_fields() {
        const MOUNTS: ItemKeys = &[("", &["disk", "partition"])];
        let base = json!([{"disk": "S1", "partition": 1, "rw": false}]);
        let mine = json!([{"disk": "S1", "partition": 1, "rw": true}]);
        let theirs = json!([
            {"disk": "S1", "partition": 1, "rw": false},
            {"disk": "S1", "partition": 2, "rw": false}
        ]);
        assert_eq!(
            merge3(&base, &mine, &theirs, MOUNTS),
            json!([
                {"disk": "S1", "partition": 1, "rw": true},
                {"disk": "S1", "partition": 2, "rw": false}
            ])
        );
    }
}
