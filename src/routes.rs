//! 한 스트리트의 끝 지점들까지 가는 길과 거기서의 가치.
//!
//! 끝 지점은 핸드가 끝나거나 다음 카드가 깔리는 곳이다. 어느 스트리트든 세 단계로 순회한다.
//!
//! 1. 내려가며 끝 지점마다 두 플레이어가 거기까지 올 확률을 구한다.
//! 2. 끝 지점들의 가치를 한꺼번에 구한다. 리버에서는 종료 노드 여러 개를 나란히 계산하고,
//!    플랍과 턴에서는 찬스 노드마다의 카드들을 스레드에 나눠 준다.
//! 3. 올라오며 결정 노드의 가치를 구한다.
//!
//! 앞의 두 단계가 여기 있다. 마지막 단계는 [`dcfr`](crate::dcfr)와
//! [`exploitability`](crate::exploitability)가 저마다의 방법으로 한다.

use std::ops::Range;

use rayon::prelude::*;

use crate::board::{Board, Lane, Rows};
use crate::spot::Player;
use crate::tables::split_reach;
use crate::tree::{Node, Terminal};
use crate::values::{Scratch, reach_after_deal, scratch, sum_in_parallel};

/// 한 노드에서 그 스트리트의 끝 지점들까지 가는 길.
///
/// 베팅의 모양만으로 정해지므로 스트리트마다 한 번 만들어 모든 보드에서 함께 쓴다.
pub(crate) struct Routes {
    /// 플레이어마다, 그 플레이어가 액션을 고르는 지점들. 위에서 아래로 내려가는 순서다.
    choices: [Vec<Choice>; 2],
    /// 플레이어마다, 길에서 만나는 도달 확률 배열의 수.
    reaches: [usize; 2],
    /// 자식을 차례로 따라가며 만나는 순서다.
    ends: Vec<End>,
    /// 가치를 구하는 플레이어마다, 끝 지점들을 나란히 계산하는 순서. 리버에서만 쓴다.
    lanes: [Vec<Lane>; 2],
}

/// 액션을 둘 이상 고를 수 있는 지점.
pub(crate) struct Choice {
    /// 여기까지 온 도달 확률이 몇 번째 배열인지.
    pub(crate) from: usize,
    /// 액션마다, 그 뒤의 도달 확률이 몇 번째 배열인지.
    pub(crate) to: Range<usize>,
    /// 액션마다, 누적값의 몇 번째 행을 쓰는지.
    pub(crate) rows: Range<usize>,
}

pub(crate) struct End {
    kind: EndKind,
    /// 플레이어마다, 여기까지 온 도달 확률이 몇 번째 배열인지.
    reaches: [usize; 2],
}

enum EndKind {
    /// 다음 카드가 깔린다. [`Node::Chance`]의 순번이다.
    Chance(usize),
    /// 핸드가 끝난다.
    Terminal(Terminal),
}

impl End {
    /// 여기까지 온 `player`의 도달 확률. `reaches`는 [`Routes::reaches`]다.
    pub(crate) fn reach<'a>(&self, player: Player, reaches: Rows<'a>) -> &'a [f64] {
        reaches.row(self.reaches[player.index()])
    }

    /// 핸드가 끝나는 곳이면 그 종료 노드, 다음 카드가 깔리는 곳이면 `None`.
    pub(crate) fn terminal(&self) -> Option<Terminal> {
        match self.kind {
            EndKind::Terminal(terminal) => Some(terminal),
            EndKind::Chance(_) => None,
        }
    }
}

impl Routes {
    pub(crate) fn new(node: &Node) -> Routes {
        let mut routes = Routes {
            choices: [Vec::new(), Vec::new()],
            // 첫 배열은 `node`에 온 도달 확률이다.
            reaches: [1, 1],
            ends: Vec::new(),
            lanes: [Vec::new(), Vec::new()],
        };
        routes.follow(node, [0, 0]);
        routes.lanes = [Player::Oop, Player::Ip].map(|hero| lanes(&routes.ends, hero));
        routes
    }

    fn follow(&mut self, node: &Node, reaches: [usize; 2]) {
        let kind = match node {
            Node::Decision(decision) => {
                if let [only] = decision.children.as_slice() {
                    // 고를 것이 하나뿐이면 도달 확률이 달라지지 않는다.
                    return self.follow(only, reaches);
                }
                let player = decision.player.index();
                let start = self.reaches[player];
                let to = start..start + decision.children.len();
                self.reaches[player] = to.end;
                self.choices[player].push(Choice {
                    from: reaches[player],
                    to: to.clone(),
                    rows: decision.rows.clone(),
                });
                for (child, to) in decision.children.iter().zip(to) {
                    let mut reaches = reaches;
                    reaches[player] = to;
                    self.follow(child, reaches);
                }
                return;
            }
            Node::Chance(index) => EndKind::Chance(*index),
            Node::Terminal(terminal) => EndKind::Terminal(*terminal),
        };
        self.ends.push(End { kind, reaches });
    }

    /// `player`의 도달 확률 배열의 수. 첫 번째는 출발하는 노드의 것이다.
    #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
    pub(crate) fn reach_count(&self, player: Player) -> usize {
        self.reaches[player.index()]
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
    pub(crate) fn choices(&self, player: Player) -> &[Choice] {
        &self.choices[player.index()]
    }

    /// `hero`의 가치를 구할 때, 끝 지점들을 나란히 계산하는 순서.
    #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
    pub(crate) fn lanes(&self, hero: Player) -> &[Lane] {
        &self.lanes[hero.index()]
    }

    /// 자식을 차례로 따라가며 만나는 순서다.
    pub(crate) fn ends(&self) -> &[End] {
        &self.ends
    }

    /// 다음 카드가 깔리는 끝 지점들의 순번.
    pub(crate) fn chances(&self) -> impl Iterator<Item = usize> {
        self.ends.iter().filter_map(|end| match end.kind {
            EndKind::Chance(index) => Some(index),
            EndKind::Terminal(_) => None,
        })
    }

    /// `player`가 `table`의 누적값대로 행동할 때, 길에서 만나는 `player`의 도달 확률들.
    /// `start`는 출발하는 노드에 온 도달 확률이다.
    pub(crate) fn reaches(&self, player: Player, table: &[f32], start: &[f64]) -> Scratch {
        let width = start.len();
        let mut reaches = scratch(self.reaches[player.index()] * width);
        reaches[..width].copy_from_slice(start);
        for choice in &self.choices[player.index()] {
            // 액션 뒤의 배열은 언제나 그 앞의 배열보다 뒤에 있다.
            let (before, after) = reaches.split_at_mut(choice.to.start * width);
            let actions = choice.to.len();
            split_reach(
                &table[choice.rows.start * width..choice.rows.end * width],
                actions,
                &before[choice.from * width..][..width],
                &mut after[..actions * width],
            );
        }
        reaches
    }

    /// 리버 보드에서 끝 지점마다 `hero`의 콤보별 가치를 구한다. 값 배열을 끝 지점의 순서로 이어
    /// 붙인 것이고 보드 순서다. 상대는 `opponent_table`의 누적값대로 행동한다.
    /// `opponent_reach`는 칸 순서다.
    pub(crate) fn river_values(
        &self,
        board: &Board,
        hero: Player,
        opponent_table: &[f32],
        opponent_reach: &[f64],
    ) -> Scratch {
        let opponent = hero.opponent();
        let mut values = scratch(self.ends.len() * board.width(hero));
        let arrivals = board.arrivals(opponent, opponent_reach);
        if arrivals.is_empty() {
            values.fill(0.0);
            return values;
        }
        let reaches = self.reaches(opponent, opponent_table, &arrivals.reach);
        let reaches = Rows {
            values: &reaches,
            width: arrivals.reach.len(),
        };
        let lanes = &self.lanes[hero.index()];
        board.settle(hero, lanes, &arrivals, reaches, &mut values);
        values
    }

    /// 플랍이나 턴 보드에서 끝 지점마다 `hero`의 콤보별 가치를 구한다. 값 배열을 끝 지점의
    /// 순서로 이어 붙인 것이고 칸 순서다.
    ///
    /// `runouts`는 다음 카드가 깔리는 끝 지점마다, 대표 카드마다 `value`에 넘길 것이다.
    /// `value`는 그 카드가 깔린 뒤의 가치를 받은 배열의 모든 칸에 쓴다.
    pub(crate) fn values_before_river<T: Send>(
        &self,
        board: &Board,
        hero: Player,
        opponent_reaches: Rows,
        mut runouts: impl Iterator<Item = Vec<T>>,
        value: impl Fn(&End, T, &[f64], &mut [f64]) + Sync,
    ) -> Scratch {
        let width = board.width(hero);
        let mut values = scratch(self.ends.len() * width);
        let ends: Vec<_> = self
            .ends
            .iter()
            .zip(values.chunks_exact_mut(width))
            .map(|(end, out)| {
                let runouts = match end.kind {
                    EndKind::Chance(_) => {
                        runouts.next().expect("카드가 깔리는 지점마다 하나씩 있다")
                    }
                    EndKind::Terminal(_) => Vec::new(),
                };
                (end, runouts, out)
            })
            .collect();
        // 지점 하나를 끝내고 다음으로 넘어가면, 마지막 카드들을 기다리는 동안 스레드가 논다.
        ends.into_par_iter().for_each(|(end, runouts, out)| {
            let reach = end.reach(hero.opponent(), opponent_reaches);
            if let EndKind::Terminal(terminal) = end.kind {
                return terminal.values(board, hero, reach, out);
            }
            let mut dealt = scratch(reach.len());
            reach_after_deal(reach, board.deals().len(), &mut dealt);
            sum_in_parallel(
                runouts.into_par_iter(),
                |runout, values| value(end, runout, &dealt, values),
                board.deals(),
                hero,
                out,
            );
        });
        values
    }
}

/// `hero`의 가치를 구할 때, 상대의 도달 확률이 같은 종료 노드끼리 묶은 것.
fn lanes(ends: &[End], hero: Player) -> Vec<Lane> {
    let mut lanes: Vec<Lane> = Vec::new();
    for (index, end) in ends.iter().enumerate() {
        let EndKind::Terminal(terminal) = end.kind else {
            continue;
        };
        let reach = end.reaches[hero.opponent().index()];
        let (payoff, stake) = terminal.payoff(hero);
        let shared = lanes
            .iter_mut()
            .any(|lane| lane.reach == reach && lane.pay(payoff, index, stake));
        if !shared {
            let mut lane = Lane::new(reach);
            lane.pay(payoff, index, stake);
            lanes.push(lane);
        }
    }
    lanes.sort_by_key(Lane::order);
    lanes
}
