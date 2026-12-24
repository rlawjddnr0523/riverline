//! 풀기 전에 벳 트리만으로 액션 경로를 검사한다.

use crate::card::{Card, CardSet};
use crate::solution::{PathError, street_after};
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::symmetry::Runouts;
use crate::tree::{Action, Terminal, TreeNode, game_tree};

/// 스팟을 풀지 않고, 푼 뒤에 [`Solution::node_at`](crate::Solution::node_at)이 `path`를 받아들일지
/// 확인한다. 받아들이지 않을 경로면 `node_at`과 같은 [`PathError`]를 돌려준다. 바깥 오류는 설정이
/// 잘못된 경우이며 [`solve`](crate::solve)와 같다.
pub fn check_node_path(
    config: &SpotConfig,
    path: &str,
) -> Result<Result<(), PathError>, SpotError> {
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let root: Shape = game_tree(
        &spot.bet_tree,
        spot.stack,
        spot.board,
        spot.previous_aggressor,
        &runouts,
    );
    Ok(walk(&root, spot.board, path))
}

/// 베팅 트리의 모양. 어느 카드가 깔려도 모양이 같아서 찬스 지점의 자식은 하나만 둔다.
enum Shape {
    Decision(Vec<(Action, Shape)>),
    Chance(Box<Shape>),
    Terminal,
}

impl Shape {
    fn has_decision(&self) -> bool {
        match self {
            Shape::Decision(_) => true,
            Shape::Chance(child) => child.has_decision(),
            Shape::Terminal => false,
        }
    }
}

impl TreeNode for Shape {
    fn decision(_: Player, _: f64, branches: Vec<(Action, Shape)>) -> Shape {
        Shape::Decision(branches)
    }

    fn chance(runouts: &Runouts, child: impl Fn(&Runouts) -> Shape) -> Shape {
        let (_, after) = &runouts.computed[0];
        Shape::Chance(Box::new(child(after)))
    }

    fn terminal(_: Terminal) -> Shape {
        Shape::Terminal
    }
}

/// `cards`가 깔린 루트에서 `path`를 따라간다. 규칙은 `Solution::node_at`과 같다.
fn walk(root: &Shape, mut cards: CardSet, path: &str) -> Result<(), PathError> {
    let mut node = root;
    let mut step = 0;
    for found in path.split('/').filter(|_| !path.is_empty()) {
        step += 1;
        match node {
            Shape::Chance(child) => {
                let card = found
                    .strip_prefix(street_after(cards))
                    .and_then(|card| card.strip_prefix(':'))
                    .and_then(|card| card.parse::<Card>().ok())
                    .filter(|&card| !cards.contains(card))
                    .ok_or_else(|| PathError::ExpectedCard {
                        step,
                        street: street_after(cards),
                        found: found.to_string(),
                    })?;
                cards.insert(card);
                node = child;
            }
            Shape::Decision(branches) => {
                node = branches
                    .iter()
                    .find(|(action, _)| action.to_string() == found)
                    .map(|(_, child)| child)
                    .ok_or_else(|| PathError::UnknownAction {
                        step,
                        found: found.to_string(),
                        available: branches.iter().map(|&(action, _)| action).collect(),
                    })?;
            }
            Shape::Terminal => {
                return Err(PathError::UnknownAction {
                    step,
                    found: found.to_string(),
                    available: Vec::new(),
                });
            }
        }
    }
    match node {
        Shape::Decision(_) => Ok(()),
        Shape::Chance(_) if !node.has_decision() => Err(PathError::HandOver { step }),
        Shape::Chance(_) => Err(PathError::AwaitingCard {
            step,
            street: street_after(cards),
        }),
        Shape::Terminal => Err(PathError::HandOver { step }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BetTree, parse_cards, solve};

    /// 검사가 `node_at`과 어긋나지 않는지, 결정 노드에서 갈 수 있는 모든 경로와 거기에 잘못된
    /// 단계를 붙인 경로로 비교한다.
    #[test]
    fn agrees_with_node_at_on_every_path() {
        let config = SpotConfig {
            board: parse_cards("Ks7d2c5h").unwrap(),
            oop_range: "AA,76s".parse().unwrap(),
            ip_range: "KK,AQs".parse().unwrap(),
            starting_pot: 100.0,
            effective_stack: 300.0,
            previous_aggressor: Some(Player::Ip),
            bet_tree: BetTree::default(),
            max_iterations: 1,
            ..SpotConfig::default()
        };
        let solution = solve(&config).unwrap();
        let steps = [
            "check", "bet50", "bet100", "allin", "fold", "call", "raise3", "bet33", "river:2h",
            "river:Ks", "turn:2h",
        ];
        let mut paths = vec![String::new()];
        let mut checked = 0;
        while let Some(path) = paths.pop() {
            let expected = solution.node_at(&path).map(|_| ());
            assert_eq!(check_node_path(&config, &path).unwrap(), expected, "{path}");
            checked += 1;
            // 경로가 틀린 뒤에는 더 뻗지 않는다.
            let open = matches!(
                expected,
                Ok(()) | Err(PathError::AwaitingCard { .. } | PathError::HandOver { .. })
            );
            if open && path.split('/').count() < 8 {
                paths.extend(steps.iter().map(|step| {
                    if path.is_empty() {
                        step.to_string()
                    } else {
                        format!("{path}/{step}")
                    }
                }));
            }
        }
        assert!(checked > 500, "{checked}");
    }
}
