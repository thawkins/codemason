//! PR 263 review: the process-wide item claim that keeps a scheduled update,
//! a Run now of its job, an interactive run, a move and a delete of one item from
//! running at once.

use codemason_research::run_claim::{ItemRunClaim, claimed_items};

#[test]
fn test_research_run_claim_excludes_a_second_claim_until_dropped() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let root = tmp.path().join("research");
    let first = ItemRunClaim::try_claim(&root, "runtimes").expect("first claim");
    assert!(
        ItemRunClaim::try_claim(&root, "runtimes").is_none(),
        "the item is held"
    );
    assert!(
        ItemRunClaim::try_claim(&root, "other").is_some(),
        "another item is free"
    );
    drop(first);
    assert!(
        ItemRunClaim::try_claim(&root, "runtimes").is_some(),
        "dropping the claim frees the item"
    );
}

#[test]
fn test_research_run_claim_is_per_project_and_ignores_path_spelling() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    std::fs::create_dir_all(&a).expect("a");
    std::fs::create_dir_all(&b).expect("b");
    let held = ItemRunClaim::try_claim(&a.join("research"), "runtimes").expect("claim");
    assert!(
        ItemRunClaim::try_claim(&b.join("research"), "runtimes").is_some(),
        "the same name in another project is a different item"
    );
    let spelled = a.join("..").join("a").join("research");
    assert!(
        ItemRunClaim::try_claim(&spelled, "runtimes").is_none(),
        "another spelling of the same project is the same item"
    );
    drop(held);
}

/// What is held can be asked for by project, whichever way its path is written.
#[test]
fn test_claimed_items_are_those_of_the_project() {
    let here = crate::test_temp_dir().expect("temp dir");
    let there = crate::test_temp_dir().expect("temp dir");
    let root = here.path().join("research");
    assert_eq!(claimed_items(&root), Vec::<String>::new());
    let held = ItemRunClaim::try_claim(&root, "held").expect("claim");
    let _other = ItemRunClaim::try_claim(&there.path().join("research"), "other").expect("claim");
    assert_eq!(claimed_items(&root), ["held"]);
    assert_eq!(claimed_items(&here.path().join("./research")), ["held"]);
    drop(held);
    assert_eq!(claimed_items(&root), Vec::<String>::new());
}
