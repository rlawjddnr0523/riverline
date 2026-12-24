//! 프리플랍의 가치를 구할 스팟 만들기와, 여러 플랍의 값을 가치표로 모으기의 테스트.

use gto_solver::{
    BetSize, BetTree, Card, CardSet, ClassValues, Combo, FLOP_VALUE_MEMORY_LIMIT, FlopEntry,
    FlopList, FlopValueError, FlopValueTable, HandClass, Player, PreflopActions, PreflopFlop,
    PreflopGame, PreflopPlayer, Range, SpotConfig, estimate, flop_value_spot, parse_cards,
    representative_flops, solve,
};

const CLASSES: usize = HandClass::COUNT;

fn class(name: &str) -> HandClass {
    name.parse().unwrap()
}

fn flop(text: &str) -> [Card; 3] {
    parse_cards(text).unwrap().try_into().unwrap()
}

/// 시작 스택 40bb인 게임에서 `entry`로 플랍이 깔리는 지점.
fn start(entry: FlopEntry) -> PreflopFlop {
    let game = PreflopGame::new(40.0, &PreflopActions::default()).unwrap();
    let flops = game.flops().iter();
    flops
        .clone()
        .find(|flop| flop.entry == entry)
        .unwrap()
        .clone()
}

#[test]
fn the_spot_uses_the_flop_the_chips_and_the_reduced_tree() {
    let always = [1.0; CLASSES];
    let start = start(FlopEntry::LimpCheck);
    let config = flop_value_spot(&start, &always, &always, flop("Ks7d2c"), 0.01).unwrap();
    assert_eq!(config.board, parse_cards("Ks7d2c").unwrap());
    assert_eq!((config.starting_pot, config.effective_stack), (2.0, 39.0));
    assert_eq!(config.bet_tree, BetTree::reduced());
    assert_eq!(config.target_exploitability, 0.005);

    // ADR 0004에서 정한 크기이고 나머지는 앱에 보여 줄 벳 트리와 같다.
    let shown = BetTree::default();
    let reduced = BetTree {
        flop: vec![BetSize::Pot(0.5)],
        turn: vec![BetSize::Pot(0.75)],
        river: vec![BetSize::Pot(0.75), BetSize::AllIn],
        ..shown.clone()
    };
    assert_eq!(BetTree::reduced(), reduced);
    assert_eq!(shown.flop, [BetSize::Pot(0.33), BetSize::Pot(0.75)]);
}

#[test]
fn rare_hands_are_raised_to_the_minimum_weight() {
    let mut sb = [0.0; CLASSES];
    sb[class("AA").index()] = 0.25;
    sb[class("72o").index()] = 0.001;
    let mut bb = [1.0; CLASSES];
    bb[class("AKs").index()] = 0.0;
    let start = start(FlopEntry::LimpCheck);
    let config = flop_value_spot(&start, &sb, &bb, flop("Ks7d2c"), 0.01).unwrap();

    // SB가 IP, BB가 OOP다.
    let weight = |range: &Range, combo: Combo| f64::from(range.weight(combo));
    for combo in (0..Combo::COUNT).filter_map(Combo::from_index) {
        let held = HandClass::from(combo);
        let expected_sb = if held == class("AA") { 0.25 } else { 0.01 };
        let expected_bb = if held == class("AKs") { 0.01 } else { 1.0 };
        assert!((weight(&config.ip_range, combo) - expected_sb).abs() < 1e-7);
        assert!((weight(&config.oop_range, combo) - expected_bb).abs() < 1e-7);
    }
}

#[test]
fn the_last_preflop_raiser_is_the_aggressor() {
    let always = [1.0; CLASSES];
    for (entry, aggressor) in [
        (FlopEntry::LimpCheck, None),
        (FlopEntry::LimpRaiseCall, Some(Player::Oop)),
        (FlopEntry::RaiseCall, Some(Player::Ip)),
        (FlopEntry::ThreeBetCall, Some(Player::Oop)),
    ] {
        let config =
            flop_value_spot(&start(entry), &always, &always, flop("Ks7s2s"), 0.01).unwrap();
        assert_eq!(config.previous_aggressor, aggressor, "{entry}");
    }
}

/// 수트가 모두 다른 플랍이 가장 크다. 벳 트리의 레이즈 횟수가 정해져 있어 스택이 깊어져도 더
/// 커지지 않는다.
#[test]
fn every_stack_fits_in_the_memory_limit() {
    let always = [1.0; CLASSES];
    let deep = PreflopFlop {
        effective_stack: 199.0,
        ..start(FlopEntry::LimpCheck)
    };
    let config = flop_value_spot(&deep, &always, &always, flop("Ks7d2c"), 0.01).unwrap();
    let bytes = estimate(&config).unwrap().memory_bytes;
    assert!(bytes < FLOP_VALUE_MEMORY_LIMIT, "{bytes}");
}

#[test]
fn wrong_spot_inputs_are_rejected() {
    let always = [1.0; CLASSES];
    let start = start(FlopEntry::LimpCheck);
    let board = flop("Ks7d2c");
    // 1e-50은 `f32`로 줄이면 0이다.
    for min_weight in [0.0, -0.1, 1.5, 1e-50, f64::NAN] {
        let error = flop_value_spot(&start, &always, &always, board, min_weight).unwrap_err();
        assert!(matches!(error, FlopValueError::InvalidMinWeight(_)));
    }
    let mut wrong = always;
    wrong[class("AKo").index()] = 1.1;
    assert_eq!(
        flop_value_spot(&start, &always, &wrong, board, 0.01),
        Err(FlopValueError::InvalidFrequency {
            player: PreflopPlayer::Bb,
            hand_class: class("AKo"),
            frequency: 1.1,
        })
    );
    let error = flop_value_spot(&start, &always, &always, flop("KsKs2c"), 0.01).unwrap_err();
    assert!(matches!(error, FlopValueError::Spot(_)), "{error}");
}

/// 모든 콤보가 든 리버 스팟. 모으는 계산은 보드의 장수와 상관없어 빨리 풀리는 리버로 확인한다.
fn river(board: &str) -> SpotConfig {
    let all = || (0..Combo::COUNT).filter_map(Combo::from_index).collect();
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: all(),
        ip_range: all(),
        starting_pot: 2.0,
        effective_stack: 9.0,
        max_iterations: 10,
        ..SpotConfig::default()
    }
}

fn values(config: &SpotConfig, player: Player) -> ClassValues {
    solve(config).unwrap().class_values(player)
}

const BOARDS: [(f64, &str); 3] = [
    (0.5, "Ks7d2c9hJd"),
    (0.2, "AsAh8c5c2c"),
    (0.3, "QdTd9d8d3h"),
];

#[test]
fn flops_are_averaged_by_weight_and_combo_pairs() {
    let flops = BOARDS.map(|(weight, board)| (weight, values(&river(board), Player::Ip)));
    let table = FlopValueTable::from_flops(&flops).unwrap();
    for sb in HandClass::all() {
        for bb in HandClass::all() {
            let (mut sum, mut total) = (0.0, 0.0);
            for (weight, values) in &flops {
                let cell = values.get(sb, bb);
                let weight = weight * f64::from(cell.pairs);
                sum += weight * cell.ev.unwrap_or(0.0);
                total += weight;
            }
            assert!((table.sb_value(sb, bb) - sum / total).abs() < 1e-12);
        }
    }
    // AA 대 AA는 A가 두 장 깔린 보드에서 나올 수 없어 나머지 두 보드로만 평균한다.
    let aces = class("AA");
    assert_eq!(flops[1].1.get(aces, aces).pairs, 0);
}

#[test]
fn values_from_either_player_make_the_same_table() {
    let table = |players: [Player; 3]| {
        let flops: Vec<_> = BOARDS
            .iter()
            .zip(players)
            .map(|(&(weight, board), player)| (weight, values(&river(board), player)))
            .collect();
        FlopValueTable::from_flops(&flops).unwrap()
    };
    let expected = table([Player::Ip; 3]);
    let mixed = table([Player::Oop, Player::Ip, Player::Oop]);
    for sb in HandClass::all() {
        for bb in HandClass::all() {
            let difference = expected.sb_value(sb, bb) - mixed.sb_value(sb, bb);
            assert!(difference.abs() < 1e-9, "{sb} {bb}: {difference}");
        }
    }
}

#[test]
fn cells_without_a_value_are_errors() {
    let one = |config: &SpotConfig| [(1.0, values(config, Player::Ip))];
    assert_eq!(
        FlopValueTable::from_flops(&one(&river("AsAh8c5c2c"))),
        Err(FlopValueError::NoComboPairs {
            sb: class("AA"),
            bb: class("AA"),
        })
    );
    assert!(matches!(
        FlopValueTable::from_flops(&[]),
        Err(FlopValueError::NoComboPairs { .. })
    ));
    let narrow = SpotConfig {
        oop_range: "AA".parse().unwrap(),
        ..river("Ks7d2c9hJd")
    };
    assert_eq!(
        FlopValueTable::from_flops(&one(&narrow)),
        Err(FlopValueError::MissingValue {
            index: 0,
            sb: class("AA"),
            bb: class("AKs"),
        })
    );
}

#[test]
fn mixed_chips_and_wrong_weights_are_errors() {
    let flop = values(&river("Ks7d2c9hJd"), Player::Ip);
    for weight in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            FlopValueTable::from_flops(&[(weight, flop.clone())]),
            Err(FlopValueError::InvalidFlopWeight(_))
        ));
    }
    let deeper = SpotConfig {
        effective_stack: 14.0,
        ..river("Ks7d2c9hJd")
    };
    let flops = [(0.5, flop), (0.5, values(&deeper, Player::Ip))];
    assert_eq!(
        FlopValueTable::from_flops(&flops),
        Err(FlopValueError::DifferentChips { index: 1 })
    );
}

/// 대표 플랍만으로 169×169칸을 모두 채울 수 있는지 콤보를 직접 세어 확인한다.
#[test]
fn representative_flops_leave_no_cell_empty() {
    let combos: Vec<(usize, CardSet, Combo)> = (0..Combo::COUNT)
        .filter_map(Combo::from_index)
        .map(|combo| {
            let cards = combo.cards().into_iter().collect();
            (HandClass::from(combo).index(), cards, combo)
        })
        .collect();
    for list in [FlopList::Thirty, FlopList::Hundred] {
        let mut filled = vec![0; CLASSES * CLASSES];
        for flop in representative_flops(list) {
            let board: CardSet = flop.cards.into_iter().collect();
            let mut found = vec![false; CLASSES * CLASSES];
            for &(sb, cards, combo) in &combos {
                if combo.overlaps(board) {
                    continue;
                }
                for &(bb, _, other) in &combos {
                    if !other.overlaps(board) && !other.overlaps(cards) {
                        found[sb * CLASSES + bb] = true;
                    }
                }
            }
            for (filled, found) in filled.iter_mut().zip(found) {
                *filled += u32::from(found);
            }
        }
        let fewest = filled.into_iter().min().unwrap();
        println!("{list:?}: 칸마다 적어도 플랍 {fewest}개");
        assert!(fewest > 0, "{list:?}");
    }
}
