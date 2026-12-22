use gto_solver::Card;

#[test]
fn every_card_round_trips_through_notation() {
    for rank in "23456789TJQKA".chars() {
        for suit in "cdhs".chars() {
            let text = format!("{rank}{suit}");
            let card: Card = text.parse().unwrap();
            assert_eq!(card.to_string(), text);
        }
    }
}

#[test]
fn invalid_notation_is_rejected() {
    for text in ["", "A", "Asx", "1s", "Ax", "as", "AS", "10h", "A♠"] {
        assert!(text.parse::<Card>().is_err(), "{text:?}");
    }
}
