//! 여러 명 테이블의 되풀이 결과를 판정하고, 앱의 화면이 읽을 표로 바꾼다.
//!
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> all-in <사람 수> <시작 스택(bb)>`
//!   올인과 폴드만 허용해 풀고, 앞사람이 모두 폴드한 뒤의 SB와 BB를 두 명의 올인·폴드 풀이와 비교한다.
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> factor <저장 폴더>`
//!   셋이 플랍을 볼 때의 보정값이 사실은 다를 때, 구한 전략을 그대로 쓰면 자리마다 얼마나 덜 버는지 잰다.
//!   플랍은 새로 풀지 않고 `table_iteration`이 저장한 것을 읽는다.
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> share <저장 폴더>`
//!   둘이 보는 플랍을 푼 결과에서, 먼저 행동하는 자리가 승률에 비해 팟을 얼마나 얻었는지 잰다. 셋이
//!   플랍을 볼 때의 보정값을 짐작하는 데 쓴다.
//! - `cargo run --release --example table_judge -- <세 명의 승률표 파일> chart <저장 폴더> <새 파일>`
//!   앱 시제품이 읽는 표를 만든다. 결과 파일에 없는 행동마다의 손익을 저장한 플랍의 값으로 다시 구해 넣는다.

use std::collections::HashMap;
use std::error::Error;
use std::iter;
use std::path::Path;

use gto_solver::{
    FlopValueTable, HandClass, IterationConfig, PreflopAction, PreflopActions, PreflopStrategy,
    PushFoldConfig, TableGame, TableIterationConfig, TableModel, TableStart, ThreeWayEquities,
    ThreeWayFavorite, all_in_matchup, solve_push_fold,
};
use serde_json::{Map, Value, json};

/// 두 행동의 EV 차이가 이 이하인 핸드 클래스만 달라도 된다(bb).
const ALLOWED_GAP: f64 = 0.01;
/// 핸드 하나에서 이보다 드물게 오는 결정은 앱의 표에 넣지 않는다.
const CHART_REACH: f64 = 1e-4;
/// 결정에서 평균 이보다 드물게 하는 행동의 손익은 `null`로 적는다. 아무도 하지 않는 행동 뒤에서는 상대의 답이 아무
/// 패나 들고 그렇게 했다고 보고 정해져, 그 값으로 좋고 나쁨을 말할 수 없다.
const CHART_FREQUENCY: f64 = 1e-4;
const FACTORS: [f64; 5] = [0.5, 0.6, 0.7, 0.85, 1.0];
/// 결과 파일에 없는 결정을 채우는 횟수.
const FILL_PASSES: u32 = 6;
/// 저장 파일의 머리글 뒤에 오는 지문, exploitability, 반복 횟수, 시간의 바이트 수.
const HEADER: usize = "riverline flop values 1\n".len() + 28;

const USAGE: &str = "사용법: table_judge <승률표 파일> all-in <사람 수> <시작 스택(bb)>
        table_judge <승률표 파일> factor <저장 폴더>
        table_judge <승률표 파일> share <저장 폴더>
        table_judge <승률표 파일> chart <저장 폴더> <새 파일>";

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
        ("chart", [folder, to]) => chart(&equities, Path::new(folder), Path::new(to)),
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
        // 예전 결과에는 적혀 있지 않다. 그때는 맨 나중에 행동하는 사람뿐이었다.
        three_way_favorite: match result["three_way_favorite"].as_str() {
            None | Some("last") => ThreeWayFavorite::LastToAct,
            Some("raiser") => ThreeWayFavorite::Raiser,
            Some(other) => return Err(format!("모르는 기준이다: {other}").into()),
        },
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

/// 앱 시제품이 읽는 표를 적는다. 시작 패마다의 값은 `hands`의 순서로 늘어놓는다.
fn chart(equities: &ThreeWayEquities, folder: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    let (result, config) = load(folder)?;
    let mut game = config.game(equities)?;
    for (flop, table) in saved_tables(&config, &game, &result, folder)? {
        game.set_flop_values(flop, Some(&table))?;
    }
    // 결과 파일에는 행동마다의 손익이 없고, 드문 결정은 아예 없다. 저장된 전략에서 이어 풀어 함께 구한다.
    let start = strategy(&game, &result, config.common.temperature)?;
    let solution = game.solve_smoothed(
        &TableStart::Strategy(start.clone()),
        config.common.temperature,
    )?;
    let (strategy, values) = (&solution.strategy, &solution.values);
    let (mut decisions, mut moved) = (Map::new(), 0.0);
    for (index, decision) in game.decisions().iter().enumerate() {
        let (values, frequencies) = (&values.decisions[index], &strategy.frequencies[index]);
        if values.reach < CHART_REACH {
            continue;
        }
        for (at, reach) in values.class_reach.iter().enumerate() {
            let rows = iter::zip(&start.frequencies[index], frequencies);
            let apart: f64 = rows.map(|(a, b)| (a[at] - b[at]).abs()).sum();
            moved += reach * apart / 2.0;
        }
        let share = |reach: &f64| round(reach / values.reach, 7);
        let averages = &values.average_frequencies;
        let evs = iter::zip(&decision.actions, averages).zip(&values.action_evs);
        let evs = evs.map(|((&action, &average), row)| {
            let known = action == PreflopAction::Fold || average >= CHART_FREQUENCY;
            let row = row.iter().map(|ev| ev.map(|ev| round(ev, 4)));
            known.then(|| row.collect::<Vec<_>>())
        });
        let value = json!({
            "seat": decision.seat.to_string(),
            "reach": values.reach,
            "actions": decision.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "averages": averages.iter().map(|&value| round(value, 5)).collect::<Vec<_>>(),
            "shares": values.class_reach.iter().map(share).collect::<Vec<_>>(),
            "frequencies": frequencies.iter().map(|row| row.map(|value| round(value, 4)).to_vec())
                .collect::<Vec<_>>(),
            "evs": evs.collect::<Vec<_>>(),
        });
        decisions.insert(decision.path.clone(), value);
    }
    println!(
        "{}명 {}bb: {}걸음을 {:.0}초 동안 이어 풀었다. 한 판에서 저장된 전략과 다르게 고를 확률 {:.3}%, 결정 {}개 가운데 {}개를 적었다",
        config.players,
        config.common.starting_stack,
        solution.iterations,
        solution.solve_time.as_secs_f64(),
        100.0 * moved,
        game.decisions().len(),
        decisions.len()
    );
    let gains = numbers(&result["check"]["deviation_gains"]);
    let chart = json!({
        "players": config.players,
        "stack": config.common.starting_stack,
        "converged": result["converged"],
        // 확인용 플랍으로, 어느 자리든 혼자 전략을 바꿔 더 벌 수 있는 양. 확인하기 전이면 `null`이다.
        "gain": (!gains.is_empty()).then(|| most(&gains)),
        "hands": HandClass::all().map(|class| class.to_string()).collect::<Vec<_>>(),
        "decisions": decisions,
    });
    std::fs::write(to, chart.to_string())?;
    Ok(())
}

fn round(value: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(digits);
    (value * scale).round() / scale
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
