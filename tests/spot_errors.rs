//! 잘못된 스팟 설정이 알맞은 오류를 내는지 확인한다.

use gto_solver::{BetSize, Card, Player, Range, SpotConfig, SpotError, solve};

fn card(text: &str) -> Card {
    text.parse().unwrap()
}

fn valid_spot() -> SpotConfig {
    SpotConfig {
        board: ["Qh", "Qd", "8s", "5c", "2h"].map(card).to_vec(),
        oop_range: "8h8d,7c6c".parse().unwrap(),
        ip_range: "AcAd".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 100.0,
        ..SpotConfig::default()
    }
}

/// 올바른 설정을 `change`로 망가뜨려 풀었을 때의 오류.
fn error(change: impl FnOnce(&mut SpotConfig)) -> SpotError {
    let mut spot = valid_spot();
    assert!(solve(&spot).is_ok());
    change(&mut spot);
    solve(&spot).err().expect("오류가 나야 한다")
}

#[test]
fn board_must_have_three_to_five_cards() {
    assert_eq!(
        error(|spot| spot.board.truncate(2)),
        SpotError::BoardSize(2)
    );
    assert_eq!(
        error(|spot| spot.board.push(card("3c"))),
        SpotError::BoardSize(6)
    );
}

#[test]
fn board_cards_must_be_distinct() {
    assert_eq!(
        error(|spot| spot.board[4] = card("Qh")),
        SpotError::DuplicateBoardCard(card("Qh"))
    );
}

#[test]
fn ranges_must_have_a_combo_left_after_removing_board_cards() {
    assert_eq!(
        error(|spot| spot.oop_range = Range::default()),
        SpotError::EmptyRange(Player::Oop)
    );
    assert_eq!(
        error(|spot| spot.ip_range = "QhAs".parse().unwrap()),
        SpotError::EmptyRange(Player::Ip)
    );
}

#[test]
fn ranges_must_allow_at_least_one_deal() {
    // 두 플레이어가 모두 Ac를 들 수는 없다.
    assert_eq!(
        error(|spot| spot.oop_range = "AcKc".parse().unwrap()),
        SpotError::NoPossibleDeal
    );
}

#[test]
fn chips_and_bet_size_must_be_positive_and_finite() {
    for value in [0.0, -1.0, f64::INFINITY] {
        assert_eq!(
            error(|spot| spot.starting_pot = value),
            SpotError::InvalidStartingPot(value)
        );
        assert_eq!(
            error(|spot| spot.effective_stack = value),
            SpotError::InvalidEffectiveStack(value)
        );
        assert_eq!(
            error(|spot| spot.bet_tree.river = vec![BetSize::Pot(value)]),
            SpotError::InvalidBetSize(value)
        );
    }
    assert!(matches!(
        error(|spot| spot.bet_tree.river = vec![BetSize::Pot(f64::NAN)]),
        SpotError::InvalidBetSize(_)
    ));
}

#[test]
fn raise_sizes_must_be_at_least_double() {
    // 첫 레이즈가 2배보다 작으면 최소 레이즈(상대가 올린 만큼 더 올리기)에 못 미친다.
    for value in [1.5, -3.0, f64::INFINITY] {
        assert_eq!(
            error(|spot| spot.bet_tree.raise_sizes = vec![value]),
            SpotError::InvalidRaiseSize(value)
        );
    }
}

#[test]
fn all_in_threshold_must_not_be_negative() {
    assert_eq!(
        error(|spot| spot.bet_tree.all_in_threshold = -0.1),
        SpotError::InvalidAllInThreshold(-0.1)
    );
    assert!(matches!(
        error(|spot| spot.bet_tree.all_in_threshold = f64::NAN),
        SpotError::InvalidAllInThreshold(_)
    ));
}

#[test]
fn stopping_rule_must_be_usable() {
    assert_eq!(
        error(|spot| spot.target_exploitability = -0.1),
        SpotError::InvalidTargetExploitability(-0.1)
    );
    assert!(matches!(
        error(|spot| spot.target_exploitability = f64::NAN),
        SpotError::InvalidTargetExploitability(_)
    ));
    assert_eq!(
        error(|spot| spot.max_iterations = 0),
        SpotError::ZeroMaxIterations
    );
}

#[test]
fn errors_name_the_offending_cards_in_their_message() {
    let duplicate_card = error(|spot| spot.board[4] = card("Qh"));
    assert!(duplicate_card.to_string().contains("Qh"));
}
