use gto_solver::{CardSet, HandCategory, HandRank, evaluate};

/// "As Kh ..." 7장을 평가한다.
fn rank(cards: &str) -> HandRank {
    let set: CardSet = cards
        .split_whitespace()
        .map(|c| c.parse().unwrap())
        .collect();
    assert_eq!(set.len(), 7, "{cards}");
    evaluate(set)
}

#[test]
fn each_category_beats_the_one_below_it() {
    use HandCategory::*;
    let examples = [
        ("As Kd 9h 7c 5s 3d 2h", HighCard),
        ("As Ad 9h 7c 5s 3d 2h", OnePair),
        ("As Ad 9h 9c 5s 3d 2h", TwoPair),
        ("As Ad Ah 9c 5s 3d 2h", Trips),
        ("9s 8d 7h 6c 5s Ad 2h", Straight),
        ("As Js 9s 7s 5s 3d 2h", Flush),
        ("As Ad Ah 9c 9s 3d 2h", FullHouse),
        ("As Ad Ah Ac 5s 3d 2h", Quads),
        ("9s 8s 7s 6s 5s Ad Ah", StraightFlush),
    ];
    for (cards, category) in examples {
        assert_eq!(rank(cards).category(), category, "{cards}");
    }
    for pair in examples.windows(2) {
        assert!(
            rank(pair[0].0) < rank(pair[1].0),
            "{} < {}",
            pair[0].0,
            pair[1].0
        );
    }
}

#[test]
fn kickers_decide_within_the_same_category() {
    let stronger_then_weaker = [
        ("As Kd 9h 7c 5s 3d 2h", "As Kd 9h 7c 4s 3d 2h"),
        ("As Ad Kh 7c 5s 3d 2h", "Ac Ah Qh 7c 5s 3d 2h"),
        ("As Ad Kh Kc 5s 3d 2h", "As Ad Qh Qc Ks 3d 2h"),
        ("As Ad Ah Kc 5s 3d 2h", "As Ad Ah Qc Js 3d 2h"),
        ("As Js 9s 7s 5s 3d 2h", "As Js 9s 7s 4s 3d 2h"),
        ("Ks Kd Kh 2c 2s 3d 4h", "Qs Qd Qh Ac As 3d 4h"),
        ("9s 9d 9h 9c 5s 3d Ah", "9s 9d 9h 9c 5s 3d Kh"),
        ("9s 8s 7s 6s 5s 3d 2h", "5s 4s 3s 2s As Kd Kh"),
    ];
    for (stronger, weaker) in stronger_then_weaker {
        assert!(rank(stronger) > rank(weaker), "{stronger} > {weaker}");
    }
}

#[test]
fn wheel_is_the_lowest_straight() {
    let wheel = rank("As 2d 3h 4c 5s 9d Jh");
    assert_eq!(wheel.category(), HandCategory::Straight);
    assert!(wheel < rank("2s 3d 4h 5c 6s 9d Jh"));
    // A는 K-A-2처럼 가운데를 잇지 못한다.
    assert_eq!(
        rank("Qs Kd Ah 2c 3s 9d 7h").category(),
        HandCategory::HighCard
    );
}

#[test]
fn extra_cards_that_do_not_play_leave_a_tie() {
    // 보드 플레이: 보드의 브로드웨이를 둘 다 쓴다.
    assert_eq!(rank("As Kd Qh Jc Ts 2d 3h"), rank("As Kd Qh Jc Ts 4d 5h"));
    // 투페어의 세 번째 페어는 키커보다 낮으면 버려진다.
    assert_eq!(rank("As Ad Kh Kc Qs 2d 2h"), rank("Ac Ah Ks Kd Qd 3s 4h"));
    // 트리플 두 벌은 풀하우스다.
    assert_eq!(rank("As Ad Ah Kc Ks Kd 2h"), rank("Ac Ad Ah Kc Ks 3d 2h"));
}
