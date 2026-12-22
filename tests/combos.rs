use std::collections::HashSet;

use gto_solver::{Card, CardSet, Combo};

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

#[test]
fn there_are_1326_combos_with_stable_indices() {
    let mut seen = HashSet::new();
    for index in 0..Combo::COUNT {
        let combo = Combo::from_index(index).unwrap();
        assert_eq!(combo.index(), index);
        let [a, b] = combo.cards();
        assert_ne!(a, b);
        assert_eq!(Combo::new(a, b), Some(combo));
        seen.insert((a, b));
    }
    assert_eq!(Combo::COUNT, 1326);
    assert_eq!(seen.len(), 1326);
    assert_eq!(Combo::from_index(1326), None);
}

#[test]
fn card_order_does_not_matter_and_same_card_is_not_a_combo() {
    let (ace, king) = (card("As"), card("Kh"));
    assert_eq!(Combo::new(ace, king), Combo::new(king, ace));
    assert_eq!(Combo::new(ace, ace), None);
}

#[test]
fn combo_overlaps_board_only_when_it_shares_a_card() {
    let board: CardSet = ["Ks", "7d", "2c"].into_iter().map(card).collect();
    let combo = |a, b| Combo::new(card(a), card(b)).unwrap();

    assert!(combo("Ks", "Ah").overlaps(board));
    assert!(combo("Ah", "2c").overlaps(board));
    assert!(!combo("Kh", "7s").overlaps(board));
}
