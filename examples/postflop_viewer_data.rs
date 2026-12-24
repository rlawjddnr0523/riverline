//! 플랍 이후 화면 시제품(`prototype/postflop-viewer`)에 넣을 데이터를 만든다.
//! `cargo run --release --example postflop_viewer_data > prototype/postflop-viewer/data.js`
//!
//! 레인지는 플랍 이후를 승률로 어림해 푼 2인 프리플랍에서 가져오므로 화면을 보는 데만 쓴다. 파일이
//! 커지지 않게 턴과 리버는 몇 장만, 리버는 정해 둔 길에서만 넣는다.
//!
//! 옵션:
//! - `--flop 카드`: 플랍 3장. 기본 `Ks7d2c`.
//! - `--stack N`: 시작 스택(bb). 기본 25.
//! - `--save 파일`: 해답도 저장한다. 다음에 같은 파일이 있으면 풀지 않고 읽는다.

use std::error::Error;
use std::time::Instant;

use gto_solver::{
    BetTree, Card, FlopEntry, NodeDetails, PathError, PreflopActions, PreflopGame,
    PreflopSolveConfig, SavedNodeError, SavedSolution, flop_value_spot, parse_cards, solve,
};
use serde_json::{Map, Value, json};

const TURNS: [&str; 2] = ["Qs", "2h"];
const RIVERS: [&str; 1] = ["Ah"];
/// 턴 카드까지 넣는 플랍의 길.
const FLOP_LINES: [&str; 2] = ["check/check", "check/bet33/call"];
/// 리버 카드까지 넣는 턴의 길.
const TURN_LINES: [&str; 2] = ["check/check", "check/bet50/call"];
/// 가장 자주 오는 콤보와 비교해 이보다 드물게 오는 콤보는 뺀다.
const MIN_SHARE: f32 = 0.005;

fn main() -> Result<(), Box<dyn Error>> {
    let mut flop = "Ks7d2c".to_string();
    let mut stack = 25.0;
    let mut save = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg}에 값이 필요합니다"));
        match arg.as_str() {
            "--flop" => flop = value()?,
            "--stack" => stack = value()?.parse()?,
            "--save" => save = Some(value()?),
            _ => return Err(format!("모르는 옵션: {arg}").into()),
        }
    }
    let read = save.as_ref().and_then(|file| std::fs::read(file).ok());
    let mut saved = match read.and_then(|bytes| SavedSolution::from_bytes(&bytes)) {
        Some(saved) => saved,
        None => {
            let saved = solve_flop(&flop, stack)?;
            if let Some(file) = &save {
                let bytes = saved.to_bytes();
                eprintln!("해답 파일 {:.2}MB", bytes.len() as f64 / 1e6);
                std::fs::write(file, bytes)?;
            }
            saved
        }
    };

    let mut data = Data::default();
    let start = Instant::now();
    data.visit(&mut saved, "")?;
    eprintln!(
        "노드 {}개, 리버 포함 조회 {:.1}초",
        data.nodes.len(),
        start.elapsed().as_secs_f64()
    );
    let config = saved.config();
    let board: Vec<String> = config.board.iter().map(Card::to_string).collect();
    let spot = json!({
        "title": format!("{stack}bb, SB가 레이즈하고 BB가 콜한 판 (화면용으로 어림한 레인지)"),
        "board": board,
        "pot": config.starting_pot,
        "stack": config.effective_stack,
        "players": ["BB", "SB"],
        "nodes": data.nodes,
        "cards": data.cards,
        "over": data.over,
    });
    println!("window.SPOT = {spot};");
    Ok(())
}

fn solve_flop(flop: &str, stack: f64) -> Result<SavedSolution, Box<dyn Error>> {
    let cards: [Card; 3] = parse_cards(flop)?
        .try_into()
        .map_err(|_| "플랍은 3장이어야 합니다")?;
    let game = PreflopGame::new(stack, &PreflopActions::default())?;
    let values = game.equity_flop_values(PreflopGame::DEFAULT_OOP_FACTOR)?;
    let preflop = game.solve(&values, &PreflopSolveConfig::default())?;
    let (start, reach) = game
        .flops()
        .iter()
        .zip(&preflop.values.flops)
        .find(|(start, _)| start.entry == FlopEntry::RaiseCall)
        .ok_or("이 스택에는 없는 플랍 상황입니다")?;
    let mut spot = flop_value_spot(start, &reach.sb, &reach.bb, cards, 1e-5)?;
    spot.bet_tree = BetTree::default();
    spot.target_exploitability = 0.0015;
    let solution = solve(&spot)?;
    eprintln!(
        "풀이 {:.1}초, exploitability {:.3}%",
        solution.solve_time().as_secs_f64(),
        solution.exploitability() * 100.0
    );
    Ok(SavedSolution::new(&solution))
}

#[derive(Default)]
struct Data {
    nodes: Map<String, Value>,
    /// 카드를 고르는 지점마다 고를 수 있는 카드.
    cards: Map<String, Value>,
    /// 올인을 받아 카드를 끝까지 깔고 승부하는 지점.
    over: Map<String, Value>,
}

impl Data {
    fn visit(&mut self, saved: &mut SavedSolution, path: &str) -> Result<(), Box<dyn Error>> {
        match saved.node_at(path) {
            Ok(node) => {
                self.nodes.insert(path.to_string(), encode(&node));
                for action in &node.strategy.actions {
                    self.visit(saved, &join(path, &action.to_string()))?;
                }
            }
            Err(SavedNodeError::Path(PathError::AwaitingCard { street, .. })) => {
                // 이번 스트리트에서 한 행동들. 앞 스트리트가 있으면 마지막 카드의 뒤부터다.
                let line = match path.rsplit_once(':') {
                    Some((_, rest)) => rest.split_once('/').map_or("", |(_, line)| line),
                    None => path,
                };
                let (cards, lines) = match street {
                    "turn" => (&TURNS[..], FLOP_LINES),
                    _ => (&RIVERS[..], TURN_LINES),
                };
                if !lines.contains(&line) {
                    return Ok(());
                }
                self.cards.insert(path.to_string(), json!(cards));
                for card in cards {
                    self.visit(saved, &join(path, &format!("{street}:{card}")))?;
                }
            }
            Err(SavedNodeError::Path(PathError::HandOver { .. })) => {
                if !path.ends_with("fold") {
                    self.over.insert(path.to_string(), json!(1));
                }
            }
            Err(error) => return Err(format!("{path}: {error}").into()),
        }
        Ok(())
    }
}

fn join(path: &str, step: &str) -> String {
    match path {
        "" => step.to_string(),
        _ => format!("{path}/{step}"),
    }
}

/// 화면이 읽는 짧은 이름. `p` 플레이어, `a` 행동, `f` 평균 빈도, `c` 콤보마다 도달 확률·빈도·행동마다
/// EV·에퀴티.
fn encode(node: &NodeDetails) -> Value {
    let round = |value: f32, digits: i32| {
        let scale = 10f64.powi(digits);
        (f64::from(value) * scale).round() / scale
    };
    let strategy = &node.strategy;
    let reaches = strategy.combos.iter().map(|combo| combo.reach);
    let least = reaches.fold(0.0, f32::max) * MIN_SHARE;
    let combos = strategy.combos.iter().zip(&node.action_evs);
    let combos: Map<String, Value> = combos
        .filter(|(combo, _)| combo.reach > 0.0 && combo.reach >= least)
        .map(|(combo, evs)| {
            let frequencies: Vec<f64> = combo.frequencies.iter().map(|&f| round(f, 3)).collect();
            let evs: Vec<Option<f64>> = evs.iter().map(|ev| ev.map(|ev| round(ev, 3))).collect();
            let equity = combo.equity.map(|equity| round(equity, 3));
            let entry = json!([round(combo.reach, 8), frequencies, evs, equity]);
            (combo.combo.to_string(), entry)
        })
        .collect();
    let actions: Vec<String> = strategy.actions.iter().map(|a| a.to_string()).collect();
    let average: Vec<f64> = strategy
        .average_frequencies
        .iter()
        .map(|&f| round(f, 4))
        .collect();
    json!({
        "p": strategy.player as u8,
        "a": actions,
        "f": average,
        "c": combos,
    })
}
