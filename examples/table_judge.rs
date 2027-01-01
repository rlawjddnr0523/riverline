//! 여러 명 테이블의 되풀이 결과를 판정할 때 쓰는 두 가지를 잰다.
//!
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> all-in <사람 수> <시작 스택(bb)>`
//!   올인과 폴드만 허용해 풀고, 앞사람이 모두 폴드한 뒤의 SB와 BB를 두 명의 올인·폴드 풀이와 비교한다.
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> factor <저장 폴더>`
//!   셋이 플랍을 볼 때의 보정값이 사실은 다를 때, 구한 전략을 그대로 쓰면 자리마다 얼마나 덜 버는지 잰다.
//!   플랍은 새로 풀지 않고 `table_iteration`이 저장한 것을 읽는다.
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> share <저장 폴더>`
//!   둘이 보는 플랍을 푼 결과에서, 먼저 행동하는 자리가 승률에 비해 팟을 얼마나 얻었는지 잰다. 셋이
//!   플랍을 볼 때의 보정값을 짐작하는 데 쓴다.

use std::collections::HashMap;
use std::error::Error;
use std::iter;
use std::path::Path;

use gto_solver::{
    FlopValueTable, HandClass, IterationConfig, PreflopActions, PreflopStrategy, PushFoldConfig,
    TableGame, TableIterationConfig, TableModel, TableStart, ThreeWayEquities, all_in_matchup,
    solve_push_fold,
};
use serde_json::Value;

/// 두 행동의 EV 차이가 이 이하인 핸드 클래스만 달라도 된다(bb).
const ALLOWED_GAP: f64 = 0.01;
const FACTORS: [f64; 5] = [0.5, 0.6, 0.7, 0.85, 1.0];
/// 결과 파일에 없는 결정을 채우는 횟수.
const FILL_PASSES: u32 = 6;
/// 저장 파일의 머리글 뒤에 오는 지문, exploitability, 반복 횟수, 시간의 바이트 수.
const HEADER: usize = "riverline flop values 1\n".len() + 28;

const USAGE: &str = "사용법: table_judge <승률표 파일> all-in <사람 수> <시작 스택(bb)>
        table_judge <승률표 파일> factor <저장 폴더>
        table_judge <승률표 파일> share <저장 폴더>";

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let [equities, command, rest @ ..] = &args[..] else {
        return Err(USAGE.into());
    };
    let equities = ThreeWayEquities::from_bytes(&std::fs::read(equities)?)
        .ok_or("세 명의 승률표 파일이 아닙니다")?;
    match (*command, rest) {
        ("all-in", [players, stack]) => all_in(&equities, players.parse()?, stack.parse()?),
        ("factor", [folder]) => factor(&equities, Path::new(folder)),
        ("share", [folder]) => share(&equities, Path::new(folder)),
        ("raiser", [folder]) => raiser(&equities, Path::new(folder)),
        ("resolve", [folder]) => resolve(&equities, Path::new(folder)),
        _ => Err(USAGE.into()),
    }
}

fn all_in(equities: &ThreeWayEquities, players: usize, stack: f64) -> Result<(), Box<dyn Error>> {
    let exact = solve_push_fold(&PushFoldConfig {
        starting_stack: stack,
        ..PushFoldConfig::default()
    })?;
    let actions = PreflopActions::all_in_or_fold();
    let game = TableGame::many(players, stack, &actions, &TableModel::default(), equities)?;
    let temperature = IterationConfig::default().temperature;
    let solution = game.solve_smoothed(&TableStart::Fold, temperature)?;
    println!(
        "{players}명 {stack}bb 올인·폴드: {}걸음, 혼자 바꿔 더 버는 양 최대 {:.4}bb",
        solution.iterations,
        most(&solution.values.deviation_gains)
    );
    let folds = vec!["fold"; players - 2].join("/");
    let seats = [
        ("SB 올인", folds.clone(), &exact.strategy.all_in),
        ("BB 콜", format!("{folds}/allin"), &exact.strategy.call),
    ];
    for (name, path, frequencies) in seats {
        let index = game
            .decisions()
            .iter()
            .position(|decision| decision.path == path)
            .ok_or_else(|| format!("결정 {path}이(가) 없습니다"))?;
        let evs = &solution.values.decisions[index].action_evs;
        let (mut differ, mut failed) = (0, 0);
        for class in HandClass::all() {
            let at = class.index();
            let ours = solution.strategy.frequencies[index][1][at];
            if (ours >= 0.5) == (frequencies[at] >= 0.5) {
                continue;
            }
            let gap = evs[1][at].ok_or("EV가 없다")? - evs[0][at].ok_or("EV가 없다")?;
            differ += 1;
            failed += usize::from(gap.abs() > ALLOWED_GAP);
            println!(
                "  {name} {class}: 두 명 {:.0}%, 여기 {:.0}%, 두 행동의 EV 차이 {gap:.4}bb",
                100.0 * frequencies[at],
                100.0 * ours
            );
        }
        println!(
            "  {name}: 169개 중 다른 것 {differ}개, 그중 EV 차이가 {ALLOWED_GAP}bb를 넘는 것 {failed}개"
        );
    }
    Ok(())
}

fn load(folder: &Path) -> Result<(Value, TableIterationConfig), Box<dyn Error>> {
    let result: Value = serde_json::from_slice(&std::fs::read(folder.join("result.json"))?)?;
    let mut config = TableIterationConfig {
        players: result["players"].as_u64().ok_or("사람 수가 없다")? as usize,
        three_way_factor: result["three_way_factor"].as_f64().ok_or("보정값이 없다")?,
        ..TableIterationConfig::default()
    };
    config.common.starting_stack = result["starting_stack"].as_f64().ok_or("스택이 없다")?;
    Ok((result, config))
}

fn share(equities: &ThreeWayEquities, folder: &Path) -> Result<(), Box<dyn Error>> {
    let (result, config) = load(folder)?;
    let game = config.game(equities)?;
    let tables = saved_tables(&config, &game, &result, folder)?;
    let reaches = game.flop_reaches(&strategy(&game, &result, config.common.temperature)?)?;
    println!("  팟    남은 칩  이르는 비율  먼저 행동하는 자리의 승률  얻은 팟  맞는 보정값  경로");
    let mut order: Vec<usize> = tables.keys().copied().collect();
    order.sort_by(|&a, &b| reaches[b].reach.total_cmp(&reaches[a].reach));
    for flop in order {
        let (at, reach, table) = (&game.flops()[flop], &reaches[flop], &tables[&flop]);
        // 패마다: 나올 확률, 먼저 행동하는 자리의 승률과 얻은 팟의 비율.
        let mut pairs = Vec::with_capacity(CELLS);
        for ip in HandClass::all() {
            for oop in HandClass::all() {
                let matchup = all_in_matchup(oop, ip);
                let weight =
                    reach.ip[ip.index()] * reach.oop[oop.index()] * f64::from(matchup.combo_pairs);
                let got = 1.0 - table.sb_value(ip, oop) / at.pot;
                pairs.push((weight, matchup.equity(), got));
            }
        }
        let total: f64 = pairs.iter().map(|pair| pair.0).sum();
        let mean = |value: &dyn Fn(f64, f64) -> f64| {
            let sum = |&(weight, equity, got): &(f64, f64, f64)| weight * value(equity, got);
            pairs.iter().map(sum).sum::<f64>() / total
        };
        let got = mean(&|_, got| got);
        // 보정값이 클수록 더 얻으므로 반씩 좁혀 찾는다.
        let (mut low, mut high) = (0.1_f64, 10.0_f64);
        for _ in 0..60 {
            let middle = (low * high).sqrt();
            let guess = mean(&|equity, _| middle * equity / (middle * equity + 1.0 - equity));
            if guess < got {
                low = middle
            } else {
                high = middle
            }
        }
        println!(
            "  {:4.1}bb {:5.1}bb {:9.3}% {:14.1}% {:16.1}% {low:11.2}  {}",
            at.pot,
            at.effective_stack,
            100.0 * reach.reach,
            100.0 * mean(&|equity, _| equity),
            100.0 * got,
            at.path
        );
    }
    Ok(())
}

fn factor(equities: &ThreeWayEquities, folder: &Path) -> Result<(), Box<dyn Error>> {
    let (result, mut config) = load(folder)?;
    let mut game = config.game(equities)?;
    let tables = saved_tables(&config, &game, &result, folder)?;
    for (&flop, table) in &tables {
        game.set_flop_values(flop, Some(table))?;
    }
    let strategy = strategy(&game, &result, config.common.temperature)?;
    let saved = numbers(&result["deviation_gains"]);
    println!(
        "{}명 {}bb, 푼 상황 {}가지. 혼자 바꿔 더 버는 양:",
        config.players,
        config.common.starting_stack,
        tables.len()
    );
    print_gains("저장된 결과", &game, &saved);
    // 처음 것은 푼 때와 같은 보정값이라, 저장된 결과와 같아야 한다.
    let others = FACTORS
        .into_iter()
        .filter(|&factor| factor != config.three_way_factor);
    let factors: Vec<f64> = iter::once(config.three_way_factor).chain(others).collect();
    for factor in factors {
        config.three_way_factor = factor;
        let mut game = config.game(equities)?;
        for (&flop, table) in &tables {
            game.set_flop_values(flop, Some(table))?;
        }
        let gains = game.evaluate(&strategy)?.deviation_gains;
        print_gains(&format!("보정값이 {factor}"), &game, &gains);
    }
    Ok(())
}

/// 레이즈한 사람만 승률을 그대로 받고 콜한 사람은 `factor`를 곱할 때, 구한 전략이 자리마다 얼마나 덜 버는지.
fn raiser(equities: &ThreeWayEquities, folder: &Path) -> Result<(), Box<dyn Error>> {
    let (result, mut config) = load(folder)?;
    let mut game = config.game(equities)?;
    let tables = saved_tables(&config, &game, &result, folder)?;
    for (&flop, table) in &tables {
        game.set_flop_values(flop, Some(table))?;
    }
    let strategy = strategy(&game, &result, config.common.temperature)?;
    print_gains("저장된 결과", &game, &numbers(&result["deviation_gains"]));
    // SB와 나머지의 수. 둘이 같으면 SB를 따로 두지 않아도 같은 값이 나와야 한다.
    let pairs = [(0.6, 0.6), (0.7, 0.7), (0.53, 0.69), (0.45, 0.6)];
    for (sb, factor) in pairs {
        config.three_way_factor = factor;
        let mut game = config.game(equities)?;
        game.favor_raiser_over_sb(sb, factor, equities);
        for (&flop, table) in &tables {
            game.set_flop_values(flop, Some(table))?;
        }
        let values = game.evaluate(&strategy)?;
        print_gains(
            &format!("콜한 SB가 {sb}, 나머지가 {factor}"),
            &game,
            &values.deviation_gains,
        );
        let shown: Vec<String> = values
            .average_evs
            .iter()
            .map(|ev| format!("{ev:.4}"))
            .collect();
        println!("    평균 손익 {}", shown.join(", "));
        // 결정마다, 그 결정에서만 고쳐 더 버는 양(한 판에 bb)이 큰 것부터.
        let mut losses = Vec::new();
        for (index, evs) in values.decisions.iter().enumerate() {
            let played = &strategy.frequencies[index];
            let (mut loss, mut now, mut better) =
                (0.0, vec![0.0; played.len()], vec![0.0; played.len()]);
            for at in 0..HandClass::COUNT {
                let ev = |action: usize| evs.action_evs[action][at].unwrap_or(0.0);
                let best = (0..played.len())
                    .max_by(|&a, &b| ev(a).total_cmp(&ev(b)))
                    .ok_or("행동이 없다")?;
                let mine: f64 = (0..played.len())
                    .map(|action| played[action][at] * ev(action))
                    .sum();
                loss += evs.class_reach[at] * (ev(best) - mine);
                for action in 0..played.len() {
                    now[action] += evs.class_reach[at] * played[action][at] / evs.reach;
                }
                better[best] += evs.class_reach[at] / evs.reach;
            }
            losses.push((loss, index, now, better));
        }
        losses.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (loss, index, now, better) in losses.iter().take(8) {
            let decision = &game.decisions()[*index];
            let parts: Vec<String> = iter::zip(&decision.actions, iter::zip(now, better))
                .map(|(action, (now, better))| {
                    format!("{action} {:.1}→{:.1}%", 100.0 * now, 100.0 * better)
                })
                .collect();
            println!(
                "    {loss:.4}bb {} {} ({:.1}%): {}",
                decision.seat,
                decision.path,
                100.0 * values.decisions[*index].reach,
                parts.join(", ")
            );
        }
    }
    Ok(())
}

/// 저장한 둘의 플랍 값은 그대로 두고, 셋의 플랍을 나누는 방법만 바꿔 프리플랍을 다시 푼다. 방법마다, 진짜
/// 값이 다를 때 자리마다 얼마나 덜 버는지 잰다. 레인지가 바뀌면 둘의 플랍 값도 조금 달라지므로 어림이다.
fn resolve(equities: &ThreeWayEquities, folder: &Path) -> Result<(), Box<dyn Error>> {
    let (result, mut config) = load(folder)?;
    let mut old = config.game(equities)?;
    let tables = saved_tables(&config, &old, &result, folder)?;
    for (&flop, table) in &tables {
        old.set_flop_values(flop, Some(table))?;
    }
    let first = strategy(&old, &result, config.common.temperature)?;
    let pairs = [
        (0.8, 0.8),
        (0.7, 0.7),
        (0.6, 0.6),
        (0.53, 0.69),
        (0.45, 0.6),
    ];
    let mut games = vec![("지금 방식".to_string(), old)];
    for (sb, factor) in pairs {
        config.three_way_factor = factor;
        let mut game = config.game(equities)?;
        game.favor_raiser_over_sb(sb, factor, equities);
        for (&flop, table) in &tables {
            game.set_flop_values(flop, Some(table))?;
        }
        games.push((format!("SB {sb}, 나머지 {factor}"), game));
    }
    for model in [None, Some(2), Some(4)] {
        let (name, played) = match model {
            None => ("저장된 전략", first.clone()),
            Some(index) => {
                let (name, game): &(String, TableGame) = &games[index];
                let start = TableStart::Strategy(first.clone());
                let solved = game.solve_smoothed(&start, config.common.temperature)?;
                (name.as_str(), solved.strategy)
            }
        };
        println!("== 푼 방법: {name}");
        for (truth, game) in &games {
            let gains = game.evaluate(&played)?.deviation_gains;
            print_gains(&format!("사실은 {truth}"), game, &gains);
        }
    }
    Ok(())
}

fn print_gains(name: &str, game: &TableGame, gains: &[f64]) {
    let shown: Vec<String> = iter::zip(game.seats(), gains)
        .map(|(seat, gain)| format!("{seat} {gain:.4}"))
        .collect();
    println!("  {name}: 최대 {:.4}bb ({})", most(gains), shown.join(", "));
}

fn most(gains: &[f64]) -> f64 {
    gains.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

fn numbers(value: &Value) -> Vec<f64> {
    let values = value.as_array().into_iter().flatten();
    values.filter_map(Value::as_f64).collect()
}

/// 결과 파일의 전략. 거의 오지 않아 적히지 않은 결정은 다른 결정을 그대로 두고 새로 채운다.
///
/// 채우지 않고 폴드로 두면, 일부러 그리로 가는 사람이 폴드만 하는 상대들을 만나 크게 버는 것으로 나온다.
fn strategy(
    game: &TableGame,
    result: &Value,
    temperature: f64,
) -> Result<PreflopStrategy, Box<dyn Error>> {
    let saved = result["decisions"].as_array().ok_or("결정이 없다")?;
    let saved: HashMap<&str, &Value> = saved
        .iter()
        .filter_map(|decision| Some((decision["path"].as_str()?, decision)))
        .collect();
    let mut frequencies = Vec::with_capacity(game.decisions().len());
    let mut missing = Vec::new();
    for (index, decision) in game.decisions().iter().enumerate() {
        let count = decision.actions.len();
        let mut rows = vec![[1.0 / count as f64; HandClass::COUNT]; count];
        if let Some(found) = saved.get(decision.path.as_str()) {
            for (action, row) in rows.iter_mut().enumerate() {
                let values = numbers(&found["frequencies"][action]);
                *row = values.try_into().map_err(|_| "빈도의 수가 다르다")?;
            }
        } else {
            missing.push(index);
        }
        frequencies.push(rows);
    }
    let mut strategy = PreflopStrategy { frequencies };
    // 뒤의 결정부터 자리를 잡으므로, 이어지는 결정의 수만큼 되풀이하면 된다.
    for _ in 0..FILL_PASSES {
        let values = game.evaluate(&strategy)?;
        for &index in &missing {
            let evs = &values.decisions[index].action_evs;
            for at in 0..HandClass::COUNT {
                let evs: Vec<f64> = evs.iter().map(|row| row[at].unwrap_or(0.0)).collect();
                let best = evs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let likes = evs
                    .iter()
                    .map(|ev| ((ev - best) / temperature).exp().max(1e-6));
                let likes: Vec<f64> = likes.collect();
                let total: f64 = likes.iter().sum();
                for (row, like) in strategy.frequencies[index].iter_mut().zip(likes) {
                    row[at] = like / total;
                }
            }
        }
    }
    Ok(strategy)
}

/// 상황마다 바퀴의 가치표를 고르게 평균한 것. 되풀이가 마지막에 쓴 표와 같다.
fn saved_tables(
    config: &TableIterationConfig,
    game: &TableGame,
    result: &Value,
    folder: &Path,
) -> Result<HashMap<usize, FlopValueTable>, Box<dyn Error>> {
    type Cells = Vec<f64>;
    let mut last: HashMap<usize, Cells> = HashMap::new();
    let mut sums: HashMap<usize, (Cells, f64)> = HashMap::new();
    let rounds = ["rough_rounds", "rounds"].map(|key| result[key].as_array());
    for round in rounds.into_iter().flatten().flatten() {
        let batch = round["batch"].as_str().ok_or("바퀴의 이름이 없다")?;
        let flops = |key: &str| -> Vec<usize> {
            let flops = numbers(&round[key]).into_iter();
            flops.map(|flop| flop as usize).collect()
        };
        for flop in flops("solved") {
            let name = file_name(&game.flops()[flop].path);
            let (mut sum, mut total) = (vec![0.0; CELLS], vec![0.0; CELLS]);
            for card in &config.common.flops {
                let cards: String = card.cards.iter().map(ToString::to_string).collect();
                let file = folder.join(batch).join(format!("{name}-{cards}.values"));
                let bytes =
                    std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
                for (cell, bytes) in bytes[HEADER..]
                    .as_chunks::<12>()
                    .0
                    .iter()
                    .take(CELLS)
                    .enumerate()
                {
                    let pairs = u32::from_le_bytes(bytes[..4].try_into()?);
                    if pairs > 0 {
                        let weight = card.weight * f64::from(pairs);
                        sum[cell] += weight * f64::from_le_bytes(bytes[4..].try_into()?);
                        total[cell] += weight;
                    }
                }
            }
            sum.iter_mut()
                .zip(total)
                .for_each(|(sum, total)| *sum /= total);
            last.insert(flop, sum);
        }
        for flop in flops("solved").into_iter().chain(flops("reused")) {
            let (sum, rounds) = sums.entry(flop).or_insert_with(|| (vec![0.0; CELLS], 0.0));
            sum.iter_mut()
                .zip(&last[&flop])
                .for_each(|(sum, value)| *sum += value);
            *rounds += 1.0;
        }
    }
    let tables = sums.into_iter().map(|(flop, (sum, rounds))| {
        let value = |ip: HandClass, oop: HandClass| {
            sum[ip.index() * HandClass::COUNT + oop.index()] / rounds
        };
        (flop, FlopValueTable::from_fn(value))
    });
    Ok(tables.collect())
}

const CELLS: usize = HandClass::COUNT * HandClass::COUNT;

/// `table_iteration`이 저장할 때 쓰는 이름. 이어진 폴드는 수로 줄인다.
fn file_name(path: &str) -> String {
    let actions: Vec<&str> = path.split('/').collect();
    let runs = actions.chunk_by(|a, b| a == b && *a == "fold");
    let name = |run: &[&str]| match run.len() {
        1 => run[0].to_string(),
        count => format!("{}{count}", run[0]),
    };
    runs.map(name).collect::<Vec<_>>().join("-")
}
