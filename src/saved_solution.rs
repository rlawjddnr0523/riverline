//! 풀이 결과에서 플랍과 턴만 남긴 해답.
//!
//! 풀이가 쓰는 메모리의 거의 전부가 리버다. 해답에는 플랍과 턴만 남기고, 리버를 조회하면 거기까지
//! 온 레인지를 저장한 빈도로 되살려 그 리버만 다시 푼다. 리버 하나는 작은 문제라 금방 풀리고,
//! [`RIVER_TARGET`]까지 풀면 함께 푼 리버보다 정확하다.
//!
//! # 줄여 적는 값
//!
//! 빈도는 1/255, EV는 낼 수 있는 값의 폭을 65,534로 나눈 단위로 적는다. 100bb 스팟에서 EV의 단위는
//! 0.005bb 이하다.

use std::collections::HashMap;
use std::fmt;

use crate::board::unseen;
use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::node_path::walk;
use crate::range::Range;
use crate::solution::{ComboStrategy, NodeDetails, NodeStrategy, PathError, Solution, solve};
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::tree::{Action, BetSize, BetTree, Decision, Node, Street};

/// 리버를 다시 풀 때의 목표 exploitability. 그 리버의 시작 팟 대비 비율이다. 스팟의 목표로 흔히 쓰는
/// 0.0015로 다시 풀면 함께 푼 리버보다 부정확해진다.
pub const RIVER_TARGET: f64 = 0.0002;
const RIVER_MAX_ITERATIONS: u32 = 50_000;
/// 다시 푸는 리버에서, 저장된 전략으로는 오지 않는 콤보의 가중치. 가장 많이 오는 콤보가 1이다. 그런
/// 콤보도 레인지에 남겨 두어야 결과의 콤보가 함께 풀 때와 같고 EV도 나온다. 이만큼이면 다른 콤보의
/// EV는 바뀌지 않는다(ADR 0004).
const RIVER_MIN_WEIGHT: f64 = 0.00001;

/// 파일의 맨 앞. 형식이나 엔진의 결과가 바뀌면 숫자를 올린다.
const MAGIC: &[u8] = b"riverline solution 1\n";
/// 빈도의 합. 콤보마다 행동들의 빈도를 더하면 언제나 이 값이다.
const WHOLE: u8 = 255;
/// 값이 없는 칸.
const NONE: u16 = u16::MAX;
const STEPS: f64 = (NONE - 1) as f64;

/// 플랍과 턴만 남긴 해답.
pub struct SavedSolution {
    config: SpotConfig,
    exploitability: f64,
    iterations: u32,
    nodes: Vec<SavedNode>,
    /// 결정 노드의 액션 경로마다 `nodes`에서의 위치.
    index: HashMap<String, usize>,
    street: Street,
    /// 마지막으로 다시 푼 리버. 같은 리버의 노드를 이어서 볼 때 다시 풀지 않는다.
    river: Option<River>,
}

/// 결정 노드 하나. 콤보는 레인지의 순서이고 보드와 겹치는 것은 없다.
#[derive(Clone, PartialEq, Debug)]
struct SavedNode {
    average_frequencies: Vec<f32>,
    /// 콤보마다 행동 순서로.
    frequencies: Vec<u8>,
    /// `frequencies`와 같은 순서.
    action_evs: Vec<u16>,
    equities: Vec<u16>,
}

/// 다시 푼 리버.
struct River {
    /// 리버 카드까지의 액션 경로.
    path: String,
    solution: Solution,
    /// 플레이어마다, 다시 풀 때의 가중치에 곱하면 원래의 도달 확률이 되는 수.
    scales: [f32; 2],
}

/// 노드를 조회하지 못한 이유.
#[derive(Clone, PartialEq, Debug)]
pub enum SavedNodeError {
    Path(PathError),
    /// 한쪽이 저장된 전략으로는 이 리버에 오지 않아 풀 수 없다.
    NeverReached,
}

impl fmt::Display for SavedNodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SavedNodeError::Path(error) => error.fmt(f),
            SavedNodeError::NeverReached => {
                f.write_str("이 해답의 전략으로는 오지 않는 리버라 풀 수 없습니다")
            }
        }
    }
}

impl std::error::Error for SavedNodeError {}

impl SavedSolution {
    /// `solution`에서 플랍과 턴을 남긴다. 리버부터 푼 스팟은 남는 것이 없어, 조회할 때 처음부터 다시
    /// 푼다.
    pub fn new(solution: &Solution) -> SavedSolution {
        let config = solution.config();
        let spread = Spread::of(&config);
        let street = solution.street();
        let paths = decisions(street, config.board.iter().copied().collect());
        let nodes = paths
            .iter()
            .map(|(path, _, _)| {
                let details = solution.details_at(path).expect("트리에서 모은 경로다");
                SavedNode::new(&details, spread)
            })
            .collect();
        SavedSolution::assemble(
            config,
            solution.exploitability(),
            solution.iterations(),
            nodes,
        )
        .expect("이미 푼 스팟이라 설정이 올바르다")
    }

    fn assemble(
        config: SpotConfig,
        exploitability: f64,
        iterations: u32,
        nodes: Vec<SavedNode>,
    ) -> Result<SavedSolution, SpotError> {
        let spot = Spot::new(&config)?;
        let street = spot.game_tree();
        let paths = decisions(&street, spot.board).into_iter();
        let index = paths.enumerate().map(|(i, (path, _, _))| (path, i));
        Ok(SavedSolution {
            index: index.collect(),
            config,
            exploitability,
            iterations,
            nodes,
            street,
            river: None,
        })
    }

    /// 푼 스팟의 설정.
    pub fn config(&self) -> &SpotConfig {
        &self.config
    }

    /// 저장하기 전의 풀이의 exploitability. 시작 팟 대비 비율이다.
    pub fn exploitability(&self) -> f64 {
        self.exploitability
    }

    /// 저장하기 전의 풀이가 돈 반복 횟수.
    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    /// 액션 경로의 결정 노드 결과. 경로는 [`Solution::node_at`]과 같다.
    ///
    /// 리버의 노드면 그 리버를 다시 푸느라 길면 1초쯤 걸린다. 같은 리버의 다른 노드를 이어서 보면
    /// 바로 나온다.
    pub fn node_at(&mut self, path: &str) -> Result<NodeDetails, SavedNodeError> {
        let board = self.config.board.iter().copied().collect();
        walk(&self.street, board, path).map_err(SavedNodeError::Path)?;
        let Some((river, rest)) = split_at_river(path, board) else {
            return Ok(self.saved(path));
        };
        if self.river.as_ref().is_none_or(|found| found.path != river) {
            self.river = Some(self.solve_river(river)?);
        }
        let found = self.river.as_ref().expect("바로 위에서 풀었다");
        let mut details = found
            .solution
            .details_at(rest)
            .map_err(SavedNodeError::Path)?;
        let node = &mut details.strategy;
        let range = self.range(node.player);
        let scale = found.scales[node.player.index()];
        for combo in &mut node.combos {
            combo.weight = range.weight(combo.combo);
            combo.reach *= scale;
        }
        Ok(details)
    }

    fn range(&self, player: Player) -> &Range {
        match player {
            Player::Oop => &self.config.oop_range,
            Player::Ip => &self.config.ip_range,
        }
    }

    /// 플랍이나 턴의 결정 노드.
    fn saved(&self, path: &str) -> NodeDetails {
        let spread = Spread::of(&self.config);
        let at = self.follow(path);
        let node = &self.nodes[self.index[path]];
        let decision = at.decision();
        let player = decision.player;
        let count = decision.actions.len();
        let range = self.range(player);
        let combos = combos_on(range, at.board);
        let rows = node.frequencies.chunks_exact(count);
        let evs = node.action_evs.chunks_exact(count);
        let mut action_evs = Vec::with_capacity(node.equities.len());
        let strategies = combos.zip(rows).zip(evs).zip(&node.equities);
        let combos = strategies
            .map(|(((combo, row), evs), &equity)| {
                let frequencies: Vec<f32> = row
                    .iter()
                    .map(|&f| f32::from(f) / f32::from(WHOLE))
                    .collect();
                let evs: Vec<Option<f32>> = evs.iter().map(|&ev| spread.read(ev)).collect();
                let ev = frequencies.iter().zip(&evs).map(|(f, ev)| Some(f * (*ev)?));
                let ev = ev.sum();
                action_evs.push(evs);
                ComboStrategy {
                    combo,
                    weight: range.weight(combo),
                    reach: at.reach[player.index()][combo.index()] as f32,
                    frequencies,
                    ev,
                    equity: Spread::EQUITY.read(equity),
                }
            })
            .collect();
        NodeDetails {
            strategy: NodeStrategy {
                player,
                actions: decision.actions.clone(),
                average_frequencies: node.average_frequencies.clone(),
                combos,
            },
            action_evs,
        }
    }

    /// `path`는 리버 카드까지의 액션 경로다.
    fn solve_river(&self, path: &str) -> Result<River, SavedNodeError> {
        let at = self.follow(path);
        // 리버의 첫 결정은 OOP의 것이고, 거기까지 두 플레이어가 낸 칩은 같다.
        let paid = at.decision().invested * self.config.starting_pot;
        let mut scales = [0.0; 2];
        let mut ranges = [Range::default(), Range::default()];
        for (i, player) in [Player::Oop, Player::Ip].into_iter().enumerate() {
            let reach = &at.reach[i];
            let combos = combos_on(self.range(player), at.board);
            let most = combos.map(|c| reach[c.index()]).fold(0.0, f64::max);
            if most == 0.0 {
                return Err(SavedNodeError::NeverReached);
            }
            scales[i] = most as f32;
            ranges[i] = Range::from_combos(|combo| {
                if self.range(player).weight(combo) == 0.0 {
                    return 0.0;
                }
                (reach[combo.index()] / most).max(RIVER_MIN_WEIGHT) as f32
            });
        }
        let [oop_range, ip_range] = ranges;
        let config = SpotConfig {
            board: at.board.iter().collect(),
            oop_range,
            ip_range,
            starting_pot: self.config.starting_pot + 2.0 * paid,
            effective_stack: self.config.effective_stack - paid,
            previous_aggressor: at.aggressor,
            target_exploitability: RIVER_TARGET,
            max_iterations: RIVER_MAX_ITERATIONS,
            ..self.config.clone()
        };
        // 두 레인지의 콤보가 모두 서로 겹치면 풀 수 없다.
        let solution = solve(&config).map_err(|_| SavedNodeError::NeverReached)?;
        Ok(River {
            path: path.to_string(),
            solution,
            scales,
        })
    }

    /// `path`를 따라가며 도달 확률과 보드를 구한다. 경로는 [`walk`]로 확인한 것이다.
    fn follow(&self, path: &str) -> At<'_> {
        let mut at = At {
            street: &self.street,
            node: &self.street.root,
            board: self.config.board.iter().copied().collect(),
            reach: [Player::Oop, Player::Ip].map(|player| {
                let range = self.range(player);
                let weight = |index| Combo::from_index(index).map_or(0.0, |c| range.weight(c));
                (0..Combo::COUNT).map(|i| f64::from(weight(i))).collect()
            }),
            aggressor: self.config.previous_aggressor,
        };
        let mut aggressor = None;
        let mut walked = 0;
        for step in path.split('/').filter(|_| !path.is_empty()) {
            let before = path[..walked].trim_end_matches('/');
            walked += step.len() + 1;
            match at.node {
                Node::Chance(index) => {
                    let (_, card) = step.split_once(':').expect("확인한 경로다");
                    at.board.insert(card.parse().expect("확인한 경로다"));
                    at.street = at.street.next(*index);
                    at.node = &at.street.root;
                    at.aggressor = aggressor.take();
                }
                Node::Decision(decision) => {
                    let actions = &decision.actions;
                    let action = actions.iter().position(|a| a.to_string() == step);
                    let action = action.expect("확인한 경로다");
                    if matches!(
                        actions[action],
                        Action::Bet(_) | Action::Raise(_) | Action::AllIn
                    ) {
                        aggressor = Some(decision.player);
                    }
                    let player = decision.player;
                    let rows = self.nodes[self.index[before]]
                        .frequencies
                        .chunks_exact(actions.len());
                    let reach = &mut at.reach[player.index()];
                    for (combo, row) in combos_on(self.range(player), at.board).zip(rows) {
                        reach[combo.index()] *= f64::from(row[action]) / f64::from(WHOLE);
                    }
                    at.node = &decision.children[action];
                }
                Node::Terminal(_) => unreachable!("확인한 경로다"),
            }
        }
        at
    }

    /// 파일에 적을 내용.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        write_config(&mut out, &self.config);
        out.extend(self.exploitability.to_le_bytes());
        out.extend(self.iterations.to_le_bytes());
        for node in &self.nodes {
            for frequency in &node.average_frequencies {
                out.extend(frequency.to_le_bytes());
            }
            out.extend(&node.frequencies);
            for value in node.action_evs.iter().chain(&node.equities) {
                out.extend(value.to_le_bytes());
            }
        }
        out.extend(checksum(&out).to_le_bytes());
        out
    }

    /// [`to_bytes`](SavedSolution::to_bytes)로 적은 내용을 읽는다. 다른 형식이거나 깨졌으면 `None`이다.
    pub fn from_bytes(bytes: &[u8]) -> Option<SavedSolution> {
        let (content, sum) = bytes.split_last_chunk()?;
        if checksum(content) != u64::from_le_bytes(*sum) {
            return None;
        }
        let mut rest = content.strip_prefix(MAGIC)?;
        let config = read_config(&mut rest)?;
        let exploitability = f64::from_le_bytes(take(&mut rest)?);
        let iterations = u32::from_le_bytes(take(&mut rest)?);
        let mut saved =
            SavedSolution::assemble(config, exploitability, iterations, Vec::new()).ok()?;
        let board = saved.config.board.iter().copied().collect();
        let mut nodes = Vec::with_capacity(saved.index.len());
        for (_, decision, board) in decisions(&saved.street, board) {
            let actions = decision.actions.len();
            let combos = combos_on(saved.range(decision.player), board).count();
            let average = (0..actions).map(|_| take(&mut rest).map(f32::from_le_bytes));
            let average_frequencies = average.collect::<Option<_>>()?;
            let (frequencies, after) = rest.split_at_checked(combos * actions)?;
            rest = after;
            let mut values = |count| -> Option<Vec<u16>> {
                (0..count)
                    .map(|_| take(&mut rest).map(u16::from_le_bytes))
                    .collect()
            };
            nodes.push(SavedNode {
                average_frequencies,
                frequencies: frequencies.to_vec(),
                action_evs: values(combos * actions)?,
                equities: values(combos)?,
            });
        }
        saved.nodes = nodes;
        rest.is_empty().then_some(saved)
    }
}

/// 경로를 따라 도착한 지점.
struct At<'a> {
    street: &'a Street,
    node: &'a Node,
    board: CardSet,
    /// 플레이어마다, 콤보 인덱스마다의 도달 확률.
    reach: [Vec<f64>; 2],
    /// 앞 스트리트에서 마지막으로 벳·레이즈한 플레이어.
    aggressor: Option<Player>,
}

impl At<'_> {
    fn decision(&self) -> &Decision {
        let Node::Decision(decision) = self.node else {
            unreachable!("결정 노드로 가는 경로만 받는다");
        };
        decision
    }
}

impl SavedNode {
    fn new(details: &NodeDetails, spread: Spread) -> SavedNode {
        let node = &details.strategy;
        SavedNode {
            average_frequencies: node.average_frequencies.clone(),
            frequencies: node
                .combos
                .iter()
                .flat_map(|combo| shares(&combo.frequencies))
                .collect(),
            action_evs: details
                .action_evs
                .iter()
                .flatten()
                .map(|&ev| spread.write(ev))
                .collect(),
            equities: node
                .combos
                .iter()
                .map(|combo| Spread::EQUITY.write(combo.equity))
                .collect(),
        }
    }
}

/// 빈도를 합이 [`WHOLE`]인 정수로 나눈다. 내림한 뒤 남은 몫은 많이 버려진 것부터 하나씩 준다.
fn shares(frequencies: &[f32]) -> Vec<u8> {
    let exact: Vec<f64> = frequencies
        .iter()
        .map(|&f| f64::from(f).clamp(0.0, 1.0) * f64::from(WHOLE))
        .collect();
    let mut shares: Vec<u8> = exact.iter().map(|&share| share as u8).collect();
    let given: u32 = shares.iter().map(|&share| u32::from(share)).sum();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|&a, &b| exact[b].fract().total_cmp(&exact[a].fract()));
    let left = u32::from(WHOLE).saturating_sub(given) as usize;
    for &action in order.iter().cycle().take(left) {
        shares[action] = shares[action].saturating_add(1);
    }
    shares
}

/// 65,534칸으로 나눠 적는 값의 범위.
#[derive(Clone, Copy)]
struct Spread {
    low: f64,
    width: f64,
}

impl Spread {
    const EQUITY: Spread = Spread {
        low: 0.0,
        width: 1.0,
    };

    /// EV는 남은 칩을 모두 잃을 때 가장 작고, 팟과 상대의 칩을 모두 얻을 때 가장 크다.
    fn of(config: &SpotConfig) -> Spread {
        Spread {
            low: -config.effective_stack,
            width: config.starting_pot + 3.0 * config.effective_stack,
        }
    }

    fn write(self, value: Option<f32>) -> u16 {
        value.map_or(NONE, |value| {
            let share = (f64::from(value) - self.low) / self.width;
            (share.clamp(0.0, 1.0) * STEPS).round() as u16
        })
    }

    fn read(self, value: u16) -> Option<f32> {
        (value != NONE).then(|| (self.low + f64::from(value) / STEPS * self.width) as f32)
    }
}

/// `range`에서 `board`와 겹치지 않는 콤보를 [`NodeStrategy::combos`]의 순서로.
fn combos_on(range: &Range, board: CardSet) -> impl Iterator<Item = Combo> {
    let live = range
        .iter()
        .filter(move |(combo, _)| !combo.overlaps(board));
    live.map(|(combo, _)| combo)
}

/// 플랍과 턴의 결정 노드마다 액션 경로와 보드. 파일에도 이 순서로 적는다.
fn decisions(street: &Street, board: CardSet) -> Vec<(String, &Decision, CardSet)> {
    fn visit<'a>(
        street: &'a Street,
        node: &'a Node,
        path: &str,
        board: CardSet,
        out: &mut Vec<(String, &'a Decision, CardSet)>,
    ) {
        let join = |step: String| match path {
            "" => step,
            _ => format!("{path}/{step}"),
        };
        match node {
            Node::Decision(decision) => {
                out.push((path.to_string(), decision, board));
                for (action, child) in decision.actions.iter().zip(&decision.children) {
                    visit(street, child, &join(action.to_string()), board, out);
                }
            }
            Node::Chance(index) if board.len() == 3 => {
                let next = street.next(*index);
                for card in unseen(board) {
                    let mut board = board;
                    board.insert(card);
                    visit(next, &next.root, &join(format!("turn:{card}")), board, out);
                }
            }
            Node::Chance(_) | Node::Terminal(_) => {}
        }
    }
    let mut out = Vec::new();
    if board.len() < 5 {
        visit(street, &street.root, "", board, &mut out);
    }
    out
}

/// 리버의 노드면 리버 카드까지의 경로와 그 뒤의 경로. `board`는 스팟의 보드다.
fn split_at_river(path: &str, board: CardSet) -> Option<(&str, &str)> {
    if board.len() == 5 {
        return Some(("", path));
    }
    let start = path.find("river:")?;
    let end = path[start..].find('/').map_or(path.len(), |i| start + i);
    Some((&path[..end], path[end..].trim_start_matches('/')))
}

/// 스레드 수는 해답과 상관없어 적지 않는다.
fn write_config(out: &mut Vec<u8>, config: &SpotConfig) {
    let mut cards = 0u64;
    for card in &config.board {
        cards |= 1 << card.index();
    }
    out.extend(cards.to_le_bytes());
    for range in [&config.oop_range, &config.ip_range] {
        out.extend((range.iter().count() as u16).to_le_bytes());
        for (combo, weight) in range.iter() {
            out.extend((combo.index() as u16).to_le_bytes());
            out.extend(weight.to_le_bytes());
        }
    }
    let tree = &config.bet_tree;
    for sizes in [&tree.flop, &tree.turn, &tree.river] {
        out.push(sizes.len() as u8);
        for size in sizes {
            // 비율은 언제나 0보다 크므로 0은 올인으로 쓴다.
            let size = match *size {
                BetSize::Pot(fraction) => fraction,
                BetSize::AllIn => 0.0,
            };
            out.extend(size.to_le_bytes());
        }
    }
    out.push(tree.raise_sizes.len() as u8);
    for size in &tree.raise_sizes {
        out.extend(size.to_le_bytes());
    }
    out.extend(tree.raise_cap.to_le_bytes());
    out.push(u8::from(tree.donk_bet));
    out.push(match config.previous_aggressor {
        None => 0,
        Some(Player::Oop) => 1,
        Some(Player::Ip) => 2,
    });
    out.extend(config.max_iterations.to_le_bytes());
    for value in [
        tree.all_in_threshold,
        config.starting_pot,
        config.effective_stack,
        config.target_exploitability,
    ] {
        out.extend(value.to_le_bytes());
    }
}

fn read_config(rest: &mut &[u8]) -> Option<SpotConfig> {
    let cards = u64::from_le_bytes(take(rest)?);
    let board = (0..52)
        .filter(|index| cards >> index & 1 == 1)
        .filter_map(Card::from_index)
        .collect();
    let mut ranges = [Range::default(), Range::default()];
    for range in &mut ranges {
        let mut weights = vec![0.0; Combo::COUNT];
        for _ in 0..u16::from_le_bytes(take(rest)?) {
            let index = usize::from(u16::from_le_bytes(take(rest)?));
            *weights.get_mut(index)? = f32::from_le_bytes(take(rest)?);
        }
        *range = Range::from_combos(|combo| weights[combo.index()]);
    }
    let [oop_range, ip_range] = ranges;
    let mut sizes = || -> Option<Vec<f64>> {
        let [count] = take(rest)?;
        (0..count)
            .map(|_| take(rest).map(f64::from_le_bytes))
            .collect()
    };
    let bet = |size| match size {
        0.0 => BetSize::AllIn,
        fraction => BetSize::Pot(fraction),
    };
    let [flop, turn, river, raise_sizes] = [sizes()?, sizes()?, sizes()?, sizes()?];
    let [flop, turn, river] = [flop, turn, river].map(|sizes| sizes.into_iter().map(bet).collect());
    let raise_cap = u32::from_le_bytes(take(rest)?);
    let [donk_bet, aggressor] = take(rest)?;
    let max_iterations = u32::from_le_bytes(take(rest)?);
    let mut number = || take(rest).map(f64::from_le_bytes);
    let all_in_threshold = number()?;
    Some(SpotConfig {
        board,
        oop_range,
        ip_range,
        starting_pot: number()?,
        effective_stack: number()?,
        previous_aggressor: match aggressor {
            0 => None,
            1 => Some(Player::Oop),
            2 => Some(Player::Ip),
            _ => return None,
        },
        bet_tree: BetTree {
            flop,
            turn,
            river,
            raise_sizes,
            raise_cap,
            donk_bet: donk_bet == 1,
            all_in_threshold,
        },
        target_exploitability: number()?,
        max_iterations,
        threads: 0,
    })
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (taken, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*taken)
}

/// FNV-1a.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
