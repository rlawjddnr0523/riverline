//! 플랍 하나를 풀고 핸드 클래스 쌍마다의 값을 구하며 시간과 메모리를 잰다.
//! `cargo run --release --example flop_class_values -- --flop Ks7d2c --stack 40`
//!
//! 두 플레이어의 레인지는 플랍 이후를 승률로 어림해 푼 2인 프리플랍에서 가져온다.
//!
//! 옵션:
//! - `--flop 카드`: 플랍 3장. 기본 `Ks7d2c`.
//! - `--stack N`: 시작 스택(bb). 기본 40.
//! - `--entry 상황`: `limp-check`(기본), `limp-raise-call`, `raise-call`, `3bet-call`.
//! - `--tree 벳트리`: `reduced`(줄인 것, 기본) 또는 `default`(앱에 보여 줄 것).
//! - `--min-weight N`: 레인지에 없는 핸드의 가중치.
//! - `--target N`: 목표 exploitability(시작 팟 대비 비율). 기본 0.005.
//! - `--max-iterations N`: 최대 반복 횟수.
//! - `--threads N`: 없으면 코어 수만큼 쓴다.
//! - `--estimate`: 풀지 않고 예상 메모리만 보여 준다.
//! - `--compare`: 줄인 벳 트리와 기본 벳 트리로 차례로 풀어 EV의 차이를 보여 준다. `--tree`는 쓰지
//!   않는다.

use std::time::Instant;

use gto_solver::{
    BetTree, Card, DEFAULT_MIN_WEIGHT, FLOP_VALUE_MEMORY_LIMIT, FlopEntry, HandClass, Player,
    PreflopActions, PreflopGame, PreflopSolveConfig, Progress, RootEv, SpotConfig, estimate,
    flop_value_spot, parse_cards, peak_memory_bytes, solve_observed,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut flop = "Ks7d2c".to_string();
    let mut stack = 40.0;
    let mut entry = FlopEntry::LimpCheck;
    let mut tree = BetTree::reduced();
    let mut min_weight = DEFAULT_MIN_WEIGHT;
    let mut target = None;
    let mut max_iterations = None;
    let mut threads = 0;
    let mut only_estimate = false;
    let mut compare = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg}에 값이 필요합니다"));
        match arg.as_str() {
            "--flop" => flop = value()?,
            "--stack" => stack = value()?.parse()?,
            "--entry" => {
                entry = match value()?.as_str() {
                    "limp-check" => FlopEntry::LimpCheck,
                    "limp-raise-call" => FlopEntry::LimpRaiseCall,
                    "raise-call" => FlopEntry::RaiseCall,
                    "3bet-call" => FlopEntry::ThreeBetCall,
                    other => return Err(format!("모르는 플랍 상황: {other}").into()),
                }
            }
            "--tree" => {
                tree = match value()?.as_str() {
                    "reduced" => BetTree::reduced(),
                    "default" => BetTree::default(),
                    other => return Err(format!("모르는 벳 트리: {other}").into()),
                }
            }
            "--min-weight" => min_weight = value()?.parse()?,
            "--target" => target = Some(value()?.parse()?),
            "--max-iterations" => max_iterations = Some(value()?.parse()?),
            "--threads" => threads = value()?.parse()?,
            "--estimate" => only_estimate = true,
            "--compare" => compare = true,
            _ => return Err(format!("모르는 옵션: {arg}").into()),
        }
    }
    let cards: [Card; 3] = parse_cards(&flop)?
        .try_into()
        .map_err(|_| "플랍은 3장이어야 합니다")?;

    let game = PreflopGame::new(stack, &PreflopActions::default())?;
    let values = game.equity_flop_values(PreflopGame::DEFAULT_OOP_FACTOR)?;
    let preflop = game.solve(&values, &PreflopSolveConfig::default())?;
    let (start, reach) = game
        .flops()
        .iter()
        .zip(&preflop.values.flops)
        .find(|(start, _)| start.entry == entry)
        .ok_or("이 스택에는 없는 플랍 상황입니다")?;
    let mut spot = flop_value_spot(start, &reach.sb, &reach.bb, cards, min_weight)?;
    spot.threads = threads;
    spot.target_exploitability = target.unwrap_or(spot.target_exploitability);
    spot.max_iterations = max_iterations.unwrap_or(spot.max_iterations);

    println!(
        "{flop}, {stack}bb {} (팟 {}bb, 남은 스택 {}bb), 이 플랍에 올 확률 {:.2}%",
        start.path,
        start.pot,
        start.effective_stack,
        reach.reach * 100.0
    );
    println!("최소 가중치: {min_weight}");
    let frequencies = [&reach.bb, &reach.sb];
    if !compare {
        spot.bet_tree = tree;
        measure(&spot, frequencies, min_weight, only_estimate)?;
        return Ok(());
    }

    let mut evs = Vec::new();
    for tree in [BetTree::reduced(), BetTree::default()] {
        spot.bet_tree = tree;
        evs.extend(measure(&spot, frequencies, min_weight, only_estimate)?);
    }
    if let [reduced, default] = evs.as_slice() {
        println!("기본 벳 트리에서 줄인 벳 트리로 바꿀 때 레인지에 있는 핸드의 EV 차이(bb):");
        for (side, player) in PLAYERS.into_iter().enumerate() {
            let (mut change, mut size, mut total, mut max) = (0.0, 0.0, 0.0, 0.0f64);
            for (reduced, default) in reduced[side].iter().zip(&default[side]) {
                let class = HandClass::from(reduced.combo);
                let (Some(a), Some(b)) = (reduced.ev, default.ev) else {
                    continue;
                };
                if frequencies[side][class.index()] >= min_weight {
                    let weight = f64::from(reduced.weight) * reduced.opponent_reach;
                    change += weight * (a - b);
                    size += weight * (a - b).abs();
                    total += weight;
                    max = max.max((a - b).abs());
                }
            }
            println!(
                "  {player}: 레인지 평균 {:+.5}, 콤보별 크기의 평균 {:.5}, 최대 {max:.5}",
                change / total,
                size / total
            );
        }
    }
    Ok(())
}

const PLAYERS: [Player; 2] = [Player::Oop, Player::Ip];

/// 스팟 하나를 풀고 잰 것을 출력한다. 두 플레이어의 콤보별 EV를 돌려주며, 예상 메모리만 볼 때는
/// `None`이다. `frequencies`는 OOP, IP 순이다.
fn measure(
    spot: &SpotConfig,
    frequencies: [&[f64; HandClass::COUNT]; 2],
    min_weight: f64,
    only_estimate: bool,
) -> Result<Option<[Vec<RootEv>; 2]>, Box<dyn std::error::Error>> {
    println!("벳 트리: {:?}", spot.bet_tree);
    let size = estimate(spot)?;
    println!(
        "예상 메모리: {:.2}GiB, 결정 노드 {}개",
        gib(size.memory_bytes),
        size.decision_nodes
    );
    if only_estimate {
        return Ok(None);
    }
    if size.memory_bytes > FLOP_VALUE_MEMORY_LIMIT {
        return Err(format!(
            "한도 {:.0}GiB를 넘어 풀지 않습니다",
            gib(FLOP_VALUE_MEMORY_LIMIT)
        )
        .into());
    }

    let solution = solve_observed(spot, |event| {
        if let Progress::Checked {
            iterations,
            exploitability,
            ..
        } = event
        {
            eprintln!("  {iterations}회: {:.4}%", exploitability * 100.0);
        }
    })?;
    println!(
        "풀이: {:.1}초, {}회(반복당 {:.3}초), exploitability {:.4}%",
        solution.solve_time().as_secs_f64(),
        solution.iterations(),
        solution.iteration_time().as_secs_f64(),
        solution.exploitability() * 100.0
    );
    println!("풀이까지의 최대 메모리: {}", peak());

    let started = Instant::now();
    let values = solution.class_values(Player::Ip);
    println!("클래스 쌍의 값: {:.1}초", started.elapsed().as_secs_f64());
    println!("값을 구한 뒤의 최대 메모리: {}", peak());
    let known = HandClass::all()
        .flat_map(|ip| HandClass::all().map(move |oop| (ip, oop)))
        .filter(|&(ip, oop)| values.get(ip, oop).ev.is_some())
        .count();
    println!("값이 있는 칸: {}개 중 {known}개", 169 * 169);

    println!("최선으로 대응할 때보다 잃는 EV(bb), 평균 / 최대:");
    let evs = PLAYERS.map(|player| solution.root_evs(player));
    for ((player, frequencies), evs) in PLAYERS.into_iter().zip(frequencies).zip(&evs) {
        for (name, raised) in [
            ("레인지에 있는 핸드", false),
            ("최소 가중치로 넣은 핸드", true),
        ] {
            let losses: Vec<f64> = evs
                .iter()
                .filter(|ev| {
                    let class = HandClass::from(ev.combo);
                    (frequencies[class.index()] < min_weight) == raised
                })
                .filter_map(loss)
                .collect();
            let mean = losses.iter().sum::<f64>() / losses.len() as f64;
            let max = losses.iter().copied().fold(0.0, f64::max);
            println!(
                "  {player} {name} {}콤보: {mean:.5} / {max:.5}",
                losses.len()
            );
        }
    }
    Ok(Some(evs))
}

fn loss(ev: &RootEv) -> Option<f64> {
    Some(ev.best_response_ev? - ev.ev?)
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn peak() -> String {
    peak_memory_bytes().map_or("알 수 없음".into(), |bytes| {
        format!("{:.2}GiB", gib(bytes))
    })
}
