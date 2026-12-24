//! 스팟 설정.

use std::fmt;

use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::range::Range;
use crate::symmetry::Runouts;
use crate::tree::{BetSize, BetTree, Layout, Street, game_tree};
use crate::values::zeros;

/// 헤즈업의 두 플레이어.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Player {
    /// 먼저 행동하는 플레이어(Out of Position).
    Oop,
    /// 나중에 행동하는 플레이어(In Position).
    Ip,
}

impl Player {
    pub(crate) fn opponent(self) -> Player {
        match self {
            Player::Oop => Player::Ip,
            Player::Ip => Player::Oop,
        }
    }

    /// 플레이어마다 하나씩 담은 배열의 순번. OOP, IP 순이다.
    pub(crate) fn index(self) -> usize {
        match self {
            Player::Oop => 0,
            Player::Ip => 1,
        }
    }
}

impl fmt::Display for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Player::Oop => "OOP",
            Player::Ip => "IP",
        })
    }
}

/// 풀 스팟의 설정.
#[derive(Clone, PartialEq, Debug)]
pub struct SpotConfig {
    /// 플랍 3장, 턴까지 고정한 4장, 리버까지 고정한 5장 중 하나. 깔리지 않은 카드는 모두
    /// 펼쳐 푼다.
    pub board: Vec<Card>,
    /// OOP의 레인지. 보드와 겹치는 콤보는 풀 때 빠진다.
    pub oop_range: Range,
    /// IP의 레인지. 보드와 겹치는 콤보는 풀 때 빠진다.
    pub ip_range: Range,
    /// 시작 팟(칩).
    pub starting_pot: f64,
    /// 유효 스택(칩).
    pub effective_stack: f64,
    /// 보드의 마지막 스트리트 바로 앞 스트리트에서 마지막으로 벳·레이즈한 플레이어. 체크로
    /// 끝났거나 모르면 `None`이다. IP면 동크 벳 규칙에 따라 OOP가 먼저 벳할 수 없다.
    pub previous_aggressor: Option<Player>,
    /// 유효 스택을 넘는 벳은 올인이 된다.
    pub bet_tree: BetTree,
    /// 이 값 이하가 되면 멈춘다. 시작 팟 대비 비율이다.
    pub target_exploitability: f64,
    pub max_iterations: u32,
    /// 풀이에 쓸 스레드 수. 0이면 논리 코어 수만큼 쓰고, 1이면 스레드 하나로 푼다. 스레드
    /// 수가 달라도 결과는 같다.
    pub threads: usize,
}

/// 벳 트리와 풀이 설정만 채운 기본값이다. 보드, 레인지, 칩은 비어 있어 직접 넣어야 한다.
impl Default for SpotConfig {
    fn default() -> SpotConfig {
        SpotConfig {
            board: Vec::new(),
            oop_range: Range::default(),
            ip_range: Range::default(),
            starting_pot: 0.0,
            effective_stack: 0.0,
            previous_aggressor: None,
            bet_tree: BetTree::default(),
            target_exploitability: 0.005,
            max_iterations: 10_000,
            threads: 0,
        }
    }
}

/// 스팟 설정이 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Debug)]
pub enum SpotError {
    /// 보드가 3~5장이 아니다.
    BoardSize(usize),
    DuplicateBoardCard(Card),
    /// 보드와 겹치는 콤보를 빼고 나면 레인지에 남는 콤보가 없다.
    EmptyRange(Player),
    /// 모든 콤보 쌍이 카드를 공유해서 두 레인지가 함께 나올 수 없다.
    NoPossibleDeal,
    InvalidStartingPot(f64),
    InvalidEffectiveStack(f64),
    InvalidBetSize(f64),
    InvalidRaiseSize(f64),
    InvalidAllInThreshold(f64),
    InvalidTargetExploitability(f64),
    ZeroMaxIterations,
}

impl fmt::Display for SpotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpotError::BoardSize(size) => {
                write!(f, "보드는 3~5장이어야 하는데 {size}장입니다")
            }
            SpotError::DuplicateBoardCard(card) => {
                write!(f, "보드에 {card}가 두 번 이상 있습니다")
            }
            SpotError::EmptyRange(player) => {
                write!(f, "{player} 레인지에 보드와 겹치지 않는 콤보가 없습니다")
            }
            SpotError::NoPossibleDeal => {
                f.write_str("두 레인지의 모든 콤보가 서로 겹쳐서 카드를 나눠 줄 수 없습니다")
            }
            SpotError::InvalidStartingPot(value) => {
                write!(f, "시작 팟은 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidEffectiveStack(value) => {
                write!(f, "유효 스택은 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidBetSize(value) => {
                write!(f, "벳 크기는 0보다 커야 합니다: {value}")
            }
            SpotError::InvalidRaiseSize(value) => {
                write!(f, "레이즈 크기는 2배 이상이어야 합니다: {value}")
            }
            SpotError::InvalidAllInThreshold(value) => {
                write!(f, "올인 전환 비율은 0 이상이어야 합니다: {value}")
            }
            SpotError::InvalidTargetExploitability(value) => {
                write!(f, "목표 exploitability는 0 이상이어야 합니다: {value}")
            }
            SpotError::ZeroMaxIterations => f.write_str("최대 반복 횟수는 1 이상이어야 합니다"),
        }
    }
}

impl std::error::Error for SpotError {}

/// 검증을 마치고 풀이에 바로 쓸 수 있게 정리한 스팟.
pub(crate) struct Spot {
    pub(crate) board: CardSet,
    /// 보드와 겹치는 콤보를 뺀 레인지.
    oop_range: Vec<(Combo, f32)>,
    ip_range: Vec<(Combo, f32)>,
    pub(crate) bet_tree: BetTree,
    pub(crate) previous_aggressor: Option<Player>,
    /// 시작 팟(칩).
    pub(crate) starting_pot: f64,
    /// 유효 스택. 시작 팟 대비 비율이다.
    pub(crate) stack: f64,
    pub(crate) target_exploitability: f64,
    pub(crate) max_iterations: u32,
    pub(crate) threads: usize,
}

impl Spot {
    pub(crate) fn new(config: &SpotConfig) -> Result<Spot, SpotError> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !positive(config.starting_pot) {
            return Err(SpotError::InvalidStartingPot(config.starting_pot));
        }
        if !positive(config.effective_stack) {
            return Err(SpotError::InvalidEffectiveStack(config.effective_stack));
        }
        let tree = &config.bet_tree;
        for &size in tree.flop.iter().chain(&tree.turn).chain(&tree.river) {
            if let BetSize::Pot(fraction) = size
                && !positive(fraction)
            {
                return Err(SpotError::InvalidBetSize(fraction));
            }
        }
        if let Some(&multiple) = tree
            .raise_sizes
            .iter()
            .find(|multiple| !(multiple.is_finite() && **multiple >= 2.0))
        {
            return Err(SpotError::InvalidRaiseSize(multiple));
        }
        let threshold = tree.all_in_threshold;
        if !(threshold.is_finite() && threshold >= 0.0) {
            return Err(SpotError::InvalidAllInThreshold(threshold));
        }
        let target_exploitability = config.target_exploitability;
        if !(target_exploitability.is_finite() && target_exploitability >= 0.0) {
            return Err(SpotError::InvalidTargetExploitability(
                target_exploitability,
            ));
        }
        if config.max_iterations == 0 {
            return Err(SpotError::ZeroMaxIterations);
        }

        let board = fixed_board(&config.board)?;
        let oop_range = playable_range(Player::Oop, &config.oop_range, board)?;
        let ip_range = playable_range(Player::Ip, &config.ip_range, board)?;
        let can_be_dealt = oop_range.iter().any(|(oop, _)| {
            let oop_cards = oop.cards().into_iter().collect();
            ip_range.iter().any(|(ip, _)| !ip.overlaps(oop_cards))
        });
        if !can_be_dealt {
            return Err(SpotError::NoPossibleDeal);
        }

        Ok(Spot {
            board,
            oop_range,
            ip_range,
            bet_tree: tree.clone(),
            previous_aggressor: config.previous_aggressor,
            starting_pot: config.starting_pot,
            stack: config.effective_stack / config.starting_pot,
            target_exploitability,
            max_iterations: config.max_iterations,
            threads: config.threads,
        })
    }

    /// 이 스팟을 만드는 설정. 보드는 카드 번호 순이고, 레인지에 보드와 겹치는 콤보는 없다.
    pub(crate) fn config(&self) -> SpotConfig {
        let range = |player| {
            let mut weights = vec![0.0; Combo::COUNT];
            for &(combo, weight) in self.range(player) {
                weights[combo.index()] = weight;
            }
            Range::from_combos(|combo| weights[combo.index()])
        };
        SpotConfig {
            board: self.board.iter().collect(),
            oop_range: range(Player::Oop),
            ip_range: range(Player::Ip),
            starting_pot: self.starting_pot,
            effective_stack: self.stack * self.starting_pot,
            previous_aggressor: self.previous_aggressor,
            bet_tree: self.bet_tree.clone(),
            target_exploitability: self.target_exploitability,
            max_iterations: self.max_iterations,
            threads: self.threads,
        }
    }

    pub(crate) fn layout(&self) -> Layout {
        let combos = |range: &[(Combo, f32)]| -> Vec<Combo> {
            range.iter().map(|&(combo, _)| combo).collect()
        };
        Layout::new(&combos(&self.oop_range), &combos(&self.ip_range))
    }

    /// 이 스팟의 베팅 트리.
    pub(crate) fn game_tree(&self) -> Street {
        game_tree(
            &self.bet_tree,
            self.stack,
            self.board.len(),
            self.previous_aggressor,
        )
    }

    /// 루트에서 앞으로 깔릴 카드의 구성. 수트만 다른 카드는 묶는다.
    pub(crate) fn runouts(&self, layout: &Layout) -> Runouts {
        let ranges = [self.oop_range.as_slice(), self.ip_range.as_slice()];
        Runouts::new(self.board, layout, ranges)
    }

    /// 루트에서 `player`의 도달 확률. 콤보마다 레인지의 가중치다.
    pub(crate) fn initial_reach(&self, layout: &Layout, player: Player) -> Vec<f64> {
        let mut reach = zeros(layout.width(player));
        for (&slot, &(_, weight)) in layout.slots(player).iter().zip(self.range(player)) {
            reach[slot] = f64::from(weight);
        }
        reach
    }

    pub(crate) fn range(&self, player: Player) -> &[(Combo, f32)] {
        match player {
            Player::Oop => &self.oop_range,
            Player::Ip => &self.ip_range,
        }
    }
}

fn fixed_board(cards: &[Card]) -> Result<CardSet, SpotError> {
    if !(3..=5).contains(&cards.len()) {
        return Err(SpotError::BoardSize(cards.len()));
    }
    let mut board = CardSet::default();
    for &card in cards {
        if board.contains(card) {
            return Err(SpotError::DuplicateBoardCard(card));
        }
        board.insert(card);
    }
    Ok(board)
}

/// 보드와 겹치는 콤보를 뺀다.
fn playable_range(
    player: Player,
    range: &Range,
    board: CardSet,
) -> Result<Vec<(Combo, f32)>, SpotError> {
    let playable: Vec<(Combo, f32)> = range
        .iter()
        .filter(|(combo, _)| !combo.overlaps(board))
        .collect();
    if playable.is_empty() {
        return Err(SpotError::EmptyRange(player));
    }
    Ok(playable)
}
