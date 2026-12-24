//! 노드별 누적값을 담는 배열의 배치.
//!
//! 누적값은 큰 배열 하나에 순회하는 순서대로 이어 담는다. 노드마다 따로 잡으면 수백만 조각이
//! 메모리에 흩어져, 계산보다 다음 조각을 읽어 오기를 기다리는 시간이 길어진다.
//!
//! [`Street`] 하나가 보드 하나에서 쓰는 부분은 다음 순서다.
//!
//! 1. 이 스트리트의 결정 노드들: OOP의 regret, OOP의 strategy, IP의 regret, IP의 strategy.
//!    한 번의 순회는 이 중 두세 덩어리만 처음부터 끝까지 읽는다.
//! 2. 찬스 노드마다, 대표 카드마다, 그 카드가 깔린 뒤의 스트리트가 쓰는 부분.
//!
//! 결정 노드의 누적값은 액션마다 한 행이고, 행의 길이와 순서는 그 보드의 값 배열과 같다.

use crate::board::Board;
use crate::spot::Player;
use crate::tree::{Decision, Street};
use crate::values::{scratch, zeros};

/// `board`에서 시작하는 `street`와 그 뒤 스트리트들의 누적값. 모두 0이다.
pub(crate) fn zeroed(street: &Street, board: &Board) -> Vec<f32> {
    vec![0.0; street.table_len(board.boards())]
}

/// 한 스트리트에서 `player`의 regret의 수. strategy도 이만큼이다.
fn entries(street: &Street, board: &Board, player: Player) -> usize {
    street.rows(player) * board.width(player)
}

/// 한 스트리트에서 `hero`의 누적값을 갱신할 때 쓰는 부분들.
pub(crate) struct Update<'a> {
    pub(crate) regrets: &'a mut [f32],
    pub(crate) strategy_sums: &'a mut [f32],
    pub(crate) opponent_regrets: &'a [f32],
    /// 다음 스트리트들의 누적값.
    pub(crate) below: &'a mut [f32],
}

impl<'a> Update<'a> {
    pub(crate) fn new(
        street: &Street,
        board: &Board,
        hero: Player,
        tables: &'a mut [f32],
    ) -> Update<'a> {
        let [oop, ip] = [Player::Oop, Player::Ip].map(|player| entries(street, board, player));
        let (oop_tables, rest) = tables.split_at_mut(oop * 2);
        let (ip_tables, below) = rest.split_at_mut(ip * 2);
        let ((own, own_entries), (theirs, their_entries)) = match hero {
            Player::Oop => ((oop_tables, oop), (ip_tables, ip)),
            Player::Ip => ((ip_tables, ip), (oop_tables, oop)),
        };
        let (regrets, strategy_sums) = own.split_at_mut(own_entries);
        Update {
            regrets,
            strategy_sums,
            opponent_regrets: &theirs[..their_entries],
            below,
        }
    }
}

/// 찬스 노드마다, `board` 다음에 깔리는 대표 카드마다의 스트리트와 보드와 누적값. `below`는
/// [`Update::below`]다.
pub(crate) fn runouts<'a>(
    street: &'a Street,
    board: &'a Board,
    below: &'a mut [f32],
) -> impl Iterator<Item = Vec<(&'a Street, &'a Board, &'a mut [f32])>> {
    let mut rest = below;
    street.next_streets().iter().map(move |next| {
        let runouts = board.runouts().iter();
        runouts
            .map(|board| {
                let len = next.table_len(board.boards());
                let tables = rest.split_off_mut(..len).expect("트리 전체만큼 잡았다");
                (next, board, tables)
            })
            .collect()
    })
}

/// 풀이가 끝났거나 멈춘 동안 한 스트리트의 누적값을 읽는 방법.
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub(crate) street: &'a Street,
    pub(crate) board: &'a Board,
    /// `street`와 그 뒤 스트리트들의 누적값.
    pub(crate) tables: &'a [f32],
}

impl<'a> View<'a> {
    /// `player`가 이 스트리트에서 쓴 전략의 누적값.
    pub(crate) fn strategy_sums(self, player: Player) -> &'a [f32] {
        let entries = |player| entries(self.street, self.board, player);
        let start = match player {
            Player::Oop => 0,
            Player::Ip => entries(Player::Oop) * 2,
        };
        &self.tables[start + entries(player)..][..entries(player)]
    }

    /// `decision`의 평균 전략. 칸 순서이고 길이가 `slot_count`인 값 배열을 액션 순서로 이어 붙인
    /// 것이다. 리버에서 보드와 겹치는 콤보의 빈도는 0이다.
    pub(crate) fn average_strategy(self, decision: &Decision, slot_count: usize) -> Vec<f64> {
        let player = decision.player;
        let width = self.board.width(player);
        let actions = decision.actions.len();
        let mut strategy = zeros(actions * width);
        let table = &self.strategy_sums(player)[decision.entries(width)];
        frequencies(table, actions, &mut strategy);
        if !self.board.is_river() {
            return strategy;
        }
        let mut by_slot = zeros(actions * slot_count);
        for (action, out) in by_slot.chunks_exact_mut(slot_count).enumerate() {
            let row = &strategy[action * width..][..width];
            self.board.to_slot_order(player, row, out);
        }
        by_slot
    }

    /// `index`번째 찬스 노드에서 다음에 깔리는 대표 카드마다의 스트리트.
    pub(crate) fn runouts(self, index: usize) -> Vec<View<'a>> {
        let own: usize = [Player::Oop, Player::Ip]
            .iter()
            .map(|&player| entries(self.street, self.board, player) * 2)
            .sum();
        let next = self.street.next(index);
        let mut rest = &self.tables[own + self.street.below_start(index, self.board.boards())..];
        self.board
            .runouts()
            .iter()
            .map(|board| {
                let (tables, after) = rest.split_at(next.table_len(board.boards()));
                rest = after;
                View {
                    street: next,
                    board,
                    tables,
                }
            })
            .collect()
    }
}

/// 콤보마다 양수 누적값에 비례하는 액션 빈도를 구한다. 양수가 없으면 균등하게 나눈다.
///
/// `table`은 결정 하나의 누적값이고 액션마다 한 행이다. `out`의 모든 칸에 같은 배치로 쓴다.
pub(crate) fn frequencies(table: &[f32], actions: usize, out: &mut [f64]) {
    split(table, actions, None, out);
}

/// `reach`에 [`frequencies`]를 곱해, 액션마다 그 뒤의 도달 확률을 `out`에 쓴다.
pub(crate) fn split_reach(table: &[f32], actions: usize, reach: &[f64], out: &mut [f64]) {
    split(table, actions, Some(reach), out);
}

/// 부르는 곳에 펼쳐 두어야 `reach`가 있을 때와 없을 때가 따로 최적화된다.
#[inline(always)]
fn split(table: &[f32], actions: usize, reach: Option<&[f64]>, out: &mut [f64]) {
    if out.is_empty() {
        // 깔린 카드가 레인지를 모두 막았다.
        return;
    }
    // 액션 수가 정해져 있으면 한 콤보의 값을 메모리에 내려놓지 않고 끝까지 계산한다.
    match actions {
        2 => return split_in_blocks::<2>(table, reach, out),
        3 => return split_in_blocks::<3>(table, reach, out),
        4 => return split_in_blocks::<4>(table, reach, out),
        _ => {}
    }
    let width = out.len() / actions;
    let mut sum = scratch(width);
    sum.fill(0.0);
    for (row, values) in out.chunks_exact_mut(width).zip(table.chunks_exact(width)) {
        for ((out, sum), value) in row.iter_mut().zip(&mut *sum).zip(values) {
            *out = f64::from(positive_part(*value));
            *sum += *out;
        }
    }
    for row in out.chunks_exact_mut(width) {
        for (out, &sum) in row.iter_mut().zip(&*sum) {
            *out = frequency(*out, sum, actions);
        }
        if let Some(reach) = reach {
            for (out, reach) in row.iter_mut().zip(reach) {
                *out *= reach;
            }
        }
    }
}

#[inline(always)]
fn split_in_blocks<const A: usize>(table: &[f32], reach: Option<&[f64]>, out: &mut [f64]) {
    /// 액션 네 개의 값이 모두 레지스터에 담기는 콤보 수.
    const BLOCK: usize = 8;
    let width = out.len() / A;
    let table: [&[f32]; A] = std::array::from_fn(|a| &table[a * width..][..width]);
    let mut rows = out.chunks_exact_mut(width);
    let mut out: [&mut [f64]; A] =
        std::array::from_fn(|_| rows.next().expect("액션마다 한 행씩 있다"));
    let whole = width - width % BLOCK;
    for at in (0..whole).step_by(BLOCK) {
        split_block::<A, BLOCK>(&table, reach, &mut out, at);
    }
    for at in whole..width {
        split_block::<A, 1>(&table, reach, &mut out, at);
    }
}

/// `at`번째부터 콤보 `N`개를 계산한다.
#[inline(always)]
fn split_block<const A: usize, const N: usize>(
    table: &[&[f32]; A],
    reach: Option<&[f64]>,
    out: &mut [&mut [f64]; A],
    at: usize,
) {
    let mut values = [[0.0; N]; A];
    for (values, row) in values.iter_mut().zip(table) {
        for (value, regret) in values.iter_mut().zip(&row[at..at + N]) {
            *value = f64::from(positive_part(*regret));
        }
    }
    let mut sum = values[0];
    for values in &values[1..] {
        for n in 0..N {
            sum[n] += values[n];
        }
    }
    for (row, values) in out.iter_mut().zip(&mut values) {
        for n in 0..N {
            values[n] = frequency(values[n], sum[n], A);
        }
        if let Some(reach) = reach {
            let reach = &reach[at..at + N];
            for n in 0..N {
                values[n] *= reach[n];
            }
        }
        row[at..at + N].copy_from_slice(values);
    }
}

/// `sum`은 콤보의 양수 누적값의 합이고 `positive`는 그중 한 액션의 것이다.
#[inline(always)]
fn frequency(positive: f64, sum: f64, actions: usize) -> f64 {
    if sum > 0.0 {
        positive / sum
    } else {
        1.0 / actions as f64
    }
}

/// 음수면 0으로 바꾼다. `value.max(0.0)`과 같지만 정수로 비교하면 명령 하나로 끝난다. 양수의
/// 비트는 정수로 읽어도 양수이고, 음수는 부호 비트가 켜져 있어 음수다.
#[inline(always)]
fn positive_part(value: f32) -> f32 {
    f32::from_bits((value.to_bits() as i32).max(0) as u32)
}
