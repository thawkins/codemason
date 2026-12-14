//! Tests for the `trigger_rules` storage methods (dynamic trigger rules,
//! FR-002): insert/list round trip, the exclusive fire claim, fire-once
//! disabling, and enable/delete/count.

use chrono::Utc;
use codemason_storage::storage::Storage;
use codemason_types::trigger::TriggerRule;

/// A rule with the given condition and action.
fn rule(condition: &str, action: &str) -> TriggerRule {
    TriggerRule::new(condition, action)
}

#[test]
fn test_trigger_rules_insert_and_list_round_trip() {
    let storage = Storage::open_in_memory().expect("storage");
    let a = rule("a.done exists", "run a");
    let b = rule("b.done exists", "run b");
    let c = rule("c.done exists", "run c");
    storage.insert_trigger_rule("s1", &a).expect("insert a");
    storage.insert_trigger_rule("s1", &b).expect("insert b");
    storage.insert_trigger_rule("s2", &c).expect("insert c");

    assert_eq!(storage.list_trigger_rules().expect("list").len(), 3);
    let s1 = storage.list_trigger_rules_for("s1").expect("list s1");
    assert_eq!(s1.len(), 2);
    let row = s1
        .iter()
        .find(|row| row.rule.id == a.id)
        .expect("rule a listed");
    assert_eq!(row.session_id, "s1");
    assert_eq!(row.rule.condition, "a.done exists");
    assert_eq!(row.rule.action, "run a");
    assert!(row.rule.enabled);
    assert!(row.rule.fire_once);
    assert!(!row.last_state);
    assert_eq!(row.edge_seq, 0);
}

#[test]
fn test_trigger_rules_claim_is_exclusive() {
    let storage = Storage::open_in_memory().expect("storage");
    let r = rule("x exists", "go");
    storage.insert_trigger_rule("s1", &r).expect("insert");
    let id = r.id.as_str();

    assert!(
        storage
            .claim_trigger_fire(id, 0, Utc::now(), false)
            .expect("claim")
    );
    assert!(
        !storage
            .claim_trigger_fire(id, 0, Utc::now(), false)
            .expect("claim again"),
        "a second claim of the same edge must lose"
    );
    let row = &storage.list_trigger_rules_for("s1").expect("list")[0];
    assert_eq!(row.edge_seq, 1);
    assert!(row.last_state);
    assert!(row.rule.enabled, "a repeating claim keeps the rule enabled");
}

#[test]
fn test_trigger_rules_claim_fire_once_disables() {
    let storage = Storage::open_in_memory().expect("storage");
    let r = rule("x exists", "go");
    storage.insert_trigger_rule("s1", &r).expect("insert");

    assert!(
        storage
            .claim_trigger_fire(r.id.as_str(), 0, Utc::now(), true)
            .expect("claim")
    );
    let row = &storage.list_trigger_rules_for("s1").expect("list")[0];
    assert!(!row.rule.enabled);
    assert!(row.rule.fired_at.is_some());
}

#[test]
fn test_trigger_rules_enable_delete_and_count() {
    let storage = Storage::open_in_memory().expect("storage");
    let r = rule("x exists", "go");
    storage.insert_trigger_rule("s1", &r).expect("insert");
    let id = r.id.as_str();

    assert_eq!(storage.count_trigger_rules_for("s1").expect("count"), 1);
    assert!(
        storage
            .set_trigger_rule_enabled(id, false)
            .expect("disable")
    );
    assert!(
        !storage.list_trigger_rules_for("s1").expect("list")[0]
            .rule
            .enabled
    );
    assert!(
        !storage
            .set_trigger_rule_enabled("nope", true)
            .expect("unknown")
    );
    storage.set_trigger_rule_state(id, true).expect("state");
    assert!(storage.list_trigger_rules_for("s1").expect("list")[0].last_state);
    assert!(storage.delete_trigger_rule(id).expect("delete"));
    assert!(!storage.delete_trigger_rule("nope").expect("delete unknown"));
    assert_eq!(storage.count_trigger_rules_for("s1").expect("count"), 0);
}

/// Deleting a session deletes its trigger rules, enabled or not, so a
/// disabled or fired rule of a deleted session is not kept forever.
#[test]
fn test_trigger_rules_deleted_with_their_session() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s1", "/work").expect("session");
    let mut disabled = rule("a.done exists", "run a");
    disabled.enabled = false;
    storage
        .insert_trigger_rule("s1", &disabled)
        .expect("insert");
    storage
        .insert_trigger_rule("s1", &rule("b.done exists", "run b"))
        .expect("insert");

    storage.delete_session("s1").expect("delete session");

    assert_eq!(storage.count_trigger_rules_for("s1").expect("count"), 0);
}

/// The `changes` baseline is stored with the rule, so every poller sharing
/// the database compares against the same fingerprint.
#[test]
fn test_trigger_rules_fingerprint_round_trip() {
    let storage = Storage::open_in_memory().expect("storage");
    let r = rule("a.log changes", "run a");
    storage.insert_trigger_rule("s1", &r).expect("insert");
    assert_eq!(
        storage.list_trigger_rules().expect("list")[0].fingerprint,
        None
    );

    storage
        .set_trigger_rule_fingerprint(r.id.as_str(), Some("12.5:40"))
        .expect("store fingerprint");

    assert_eq!(
        storage.list_trigger_rules().expect("list")[0]
            .fingerprint
            .as_deref(),
        Some("12.5:40")
    );
}
