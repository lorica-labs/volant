// SPDX-License-Identifier: GPL-3.0-or-later
//! One result as a Python callback plugin is handed it.

use crate::value::{Map, TaskResult, Value};

use super::result::censored_body;
use super::{LOOP_RESULTS, UNREAD};

/// The key of a hidden loop's result that says which of its items hide by their own `no_log`.
pub(crate) const HIDDEN_ITEMS: &str = "_volant_hidden_items";

/// The key the helper reads a hidden loop's items under. A module may return a `results` of its
/// own, which a hidden result leaves out.
const ITEMS: &str = "_volant_items";

/// The `no_log` a result's task rendered, or `None` when it never did: a whole loop's result, and
/// one that came before its keywords.
pub(super) fn own_no_log(result: &TaskResult, censored: bool) -> Option<bool> {
    let read = !result.0.contains_key(UNREAD) && !result.0.contains_key(LOOP_RESULTS);
    read.then_some(censored)
}

/// The items of a hidden loop as ansible-core 2.22 hands them to a callback: censored, and marked
/// `_ansible_no_log` where the item's own value hides it. `None` for any other result.
pub(super) fn hidden_items(result: &TaskResult) -> Option<Value> {
    let Some(Value::Array(items)) = result.0.get(LOOP_RESULTS) else {
        return None;
    };
    let Some(Value::Array(own)) = result.0.get(HIDDEN_ITEMS) else {
        return None;
    };
    let items = items.iter().enumerate().map(|(i, item)| {
        let mut item = match item {
            Value::Object(item) => censored_body(&TaskResult((**item).clone())),
            _ => censored_body(&TaskResult::default()),
        };
        if own.get(i) == Some(&Value::Bool(true)) {
            item.insert("_ansible_no_log".into(), true.into());
        }
        Value::from(item)
    });
    Some(Value::Array(items.collect::<Vec<_>>().into()))
}

/// A result as ansible-core's strategy holds it: the engine's own keys gone, a loop's items under
/// `results`, and `no_log` and the item's label as the keys a plugin's result is made from. The
/// label is the item itself, or the text a `loop_control.label` rendered to.
pub(super) fn plugin_data(
    result: &TaskResult,
    label: Option<&str>,
    censored: bool,
) -> Map<String, Value> {
    let hidden = hidden_items(result).filter(|_| censored);
    let own = match result.0.get(HIDDEN_ITEMS) {
        Some(Value::Array(own)) => own.contains(&Value::Bool(true)),
        _ => censored && result.0.get(UNREAD) != Some(&Value::Bool(true)),
    };
    let mut data = result.0.clone();
    if let Some(items) = data.swap_remove(LOOP_RESULTS) {
        data.insert("results".into(), super::json_doc::callback_items(&items));
    }
    data.retain(|key, _| !key.starts_with("_volant_"));
    if let Some(items) = hidden {
        data.swap_remove("results");
        data.insert(ITEMS.into(), items);
    }
    if own {
        data.insert("_ansible_no_log".into(), true.into());
    }
    if let Some(label) = label {
        let item = data
            .get("ansible_loop_var")
            .and_then(Value::as_str)
            .and_then(|name| data.get(name))
            .filter(|item| crate::executor::item_label(item) == label);
        let label = item.cloned().unwrap_or_else(|| label.into());
        data.insert("_ansible_item_label".into(), label);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::json;

    #[test]
    fn a_plugin_reads_a_result_as_the_strategy_holds_it() {
        let mut result = Map::new();
        result.insert("changed".into(), true.into());
        result.insert("_volant_diff".into(), true.into());
        result.insert(LOOP_RESULTS.into(), json!([1]));
        let data = plugin_data(&TaskResult(result), Some("x"), true);
        assert_eq!(
            Value::from(data),
            json!({
                "changed": true,
                "results": [1],
                "_ansible_no_log": true,
                "_ansible_item_label": "x",
            })
        );
    }
    /// Measured on ansible-core 2.22.1: the items of a hidden loop are censored one by one, and
    /// none of their values reaches the plugin.
    #[test]
    fn a_hidden_loop_hands_its_items_over_censored() {
        let mut result = Map::new();
        result.insert("changed".into(), false.into());
        let items =
            json!([{"changed": true, "msg": "s3cret"}, {"changed": false, "msg": "p2word"}]);
        result.insert(LOOP_RESULTS.into(), items);
        result.insert(HIDDEN_ITEMS.into(), json!([true, false]));
        let data = plugin_data(&TaskResult(result), None, true);
        assert!(!data.contains_key("results"));
        assert_eq!(data["_ansible_no_log"], true);
        let items = data[ITEMS].as_array().expect("items");
        assert_eq!(items[0]["_ansible_no_log"], true);
        assert!(items[1].get("_ansible_no_log").is_none());
        for item in items.iter() {
            assert!(item.get("censored").is_some() && item.get("msg").is_none());
        }
    }

    /// The label is the item itself; a `loop_control.label` is the text it rendered to.
    #[test]
    fn an_item_s_label_is_the_item() {
        let item = json!({"changed": false, "ansible_loop_var": "item", "item": {"name": "a"}});
        let Value::Object(item) = item else {
            unreachable!()
        };
        let item = TaskResult((*item).clone());
        let label = |text| plugin_data(&item, Some(text), false)["_ansible_item_label"].clone();
        assert_eq!(label("{'name': 'a'}"), json!({"name": "a"}));
        assert_eq!(label("chosen"), json!("chosen"));
    }
}
