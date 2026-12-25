//! The changes a person makes to a waiting list: adding, removing and taking
//! back, with the run's own rules for names and its own limits.

use codemason_app_core::app::research_review_edit::{
    Added, Alternative, Better, MAX_ALTERNATIVES, MAX_DETAILS, Property, RecipePlan, ResearchKind,
    add_alternative, add_property, add_property_again, plain_name, remove_alternative,
};
use codemason_research::recipe::plan_problem;

fn found(name: &str, sites: usize) -> Alternative {
    Alternative {
        name: name.to_string(),
        sites,
        yours: false,
        named_by: vec!["example.com".to_string()],
    }
}

fn plan(kind: ResearchKind) -> RecipePlan {
    RecipePlan {
        kind,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: "release".to_string(),
        properties: Vec::new(),
    }
}

fn names(list: &[Alternative]) -> Vec<&str> {
    list.iter().map(|option| option.name.as_str()).collect()
}

#[test]
fn test_an_added_alternative_is_cleaned_and_marked_as_yours() {
    let mut plan = plan(ResearchKind::Compare);
    assert_eq!(add_alternative(&mut plan, "  Kia \n Niro "), Ok(Added::Yes));
    let added = &plan.alternatives[0];
    assert_eq!((added.name.as_str(), added.sites), ("Kia Niro", 0));
    assert!(added.yours && added.named_by.is_empty());
    // The run's rule for names: case, spacing and punctuation do not count.
    let again = add_alternative(&mut plan, "kia-niro");
    assert_eq!(again, Ok(Added::AlreadyThere));
    assert_eq!(add_alternative(&mut plan, " \u{7} "), Ok(Added::Blank));
    assert_eq!(names(&plan.alternatives), ["Kia Niro"]);
}

/// Typing a name the run has found brings it back with the sites behind it.
#[test]
fn test_adding_a_name_from_also_seen_moves_it() {
    let mut plan = plan(ResearchKind::Compare);
    plan.also_seen = vec![found("Seat Arona", 3), found("Skoda Kamiq", 2)];
    assert_eq!(add_alternative(&mut plan, "skoda kamiq"), Ok(Added::Yes));
    assert_eq!(plan.alternatives, [found("Skoda Kamiq", 2)]);
    assert_eq!(names(&plan.also_seen), ["Seat Arona"]);
}

#[test]
fn test_a_removed_alternative_can_be_taken_back_unless_it_was_typed() {
    let mut plan = plan(ResearchKind::Compare);
    plan.alternatives = vec![found("Ford Puma", 6), found("Nissan Juke", 5)];
    plan.also_seen = vec![found("Seat Arona", 3)];
    let before = plan.alternatives[0].clone();
    remove_alternative(&mut plan, 0);
    assert_eq!(names(&plan.alternatives), ["Nissan Juke"]);
    assert_eq!(names(&plan.also_seen), ["Ford Puma", "Seat Arona"]);
    add_alternative(&mut plan, "Ford Puma").expect("room");
    assert_eq!(plan.alternatives.last(), Some(&before));

    // No page named it, so it is not something that was "also seen".
    add_alternative(&mut plan, "Kia Niro").expect("room");
    let last = plan.alternatives.len() - 1;
    remove_alternative(&mut plan, last);
    assert_eq!(names(&plan.also_seen), ["Seat Arona"]);
    // An index that is not there changes nothing.
    let unchanged = plan.clone();
    remove_alternative(&mut plan, 99);
    assert_eq!(plan, unchanged);
}

#[test]
fn test_the_run_s_own_limits_are_named() {
    let mut comparison = plan(ResearchKind::Compare);
    comparison.also_seen = vec![found("Seat Arona", 3)];
    for n in 0..MAX_ALTERNATIVES {
        assert_eq!(
            add_alternative(&mut comparison, &format!("Car {n}")),
            Ok(Added::Yes)
        );
    }
    let full = comparison.clone();
    for name in ["One More", "Seat Arona"] {
        let refusal = add_alternative(&mut comparison, name).expect_err("full");
        assert!(refusal.contains(&format!("at most {MAX_ALTERNATIVES} alternatives")));
        assert!(refusal.contains(name), "{refusal}");
        assert_eq!(comparison, full);
    }
    let mut tracker = plan(ResearchKind::Track);
    for n in 0..MAX_DETAILS {
        assert_eq!(add_property(&mut tracker, &format!("d{n}")), Ok(Added::Yes));
    }
    let refusal = add_property(&mut tracker, "price").expect_err("full");
    assert!(refusal.contains(&format!("at most {MAX_DETAILS} details")));
    assert_eq!(plan_problem(&tracker), None, "a full list is a good one");
}

/// A comparison has no limit on what a person adds, and a new property starts
/// as the run itself starts one it knows only by name.
#[test]
fn test_a_new_property_has_the_run_s_defaults() {
    let mut plan = plan(ResearchKind::Compare);
    for n in 0..20 {
        assert_eq!(add_property(&mut plan, &format!("p{n}")), Ok(Added::Yes));
    }
    assert_eq!(add_property(&mut plan, " P-3"), Ok(Added::AlreadyThere));
    assert_eq!(plan.properties[0], Property::named("p0"));
    let new = Property::named("boot size");
    assert_eq!(new.look_for, "boot size");
    assert_eq!((new.better, new.weight), (Better::Judgement, 3));
}

#[test]
fn test_a_name_is_shown_plainly() {
    let shown = plain_name("A \\| B\u{202e}\u{7}\n  C\u{200b}");
    assert_eq!(shown, "A | B C");
}

/// A property that was removed comes back as it was; another gets the run's
/// defaults.
#[test]
fn test_a_removed_property_comes_back_as_it_was() {
    let mut plan = plan(ResearchKind::Compare);
    let price = Property {
        better: Better::Lower,
        weight: 5,
        look_for: "the lowest list price".to_string(),
        ..Property::named("Price from")
    };
    let mut removed = vec![Property::named("Warranty"), price.clone()];
    let added = add_property_again(&mut plan, &mut removed, "price-from");
    assert_eq!(added, Ok(Added::Yes));
    assert_eq!(removed, [Property::named("Warranty")]);
    add_property_again(&mut plan, &mut removed, "Comfort").expect("room");
    assert_eq!(plan.properties, [price, Property::named("Comfort")]);

    // One that is refused stays among the removed.
    let mut plan = self::plan(ResearchKind::Track);
    plan.properties = (0..MAX_DETAILS)
        .map(|n| Property::named(&format!("Fact {n}")))
        .collect();
    assert!(add_property_again(&mut plan, &mut removed, "Warranty").is_err());
    assert_eq!(removed.len(), 1);
}
