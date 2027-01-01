//! JSON 설정 파일의 스팟이나 프리플랍 게임을 풀어 결과를 JSON으로 출력하는 CLI.
//!
//! 여기서는 JSON 변환만 하고, 로직은 모두 라이브러리에 둔다.

mod preflop_json;
mod progress_line;

use std::error::Error;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use gto_solver::{
    Action, BetSize, BetTree, HandClass, NodeStrategy, Player, PushFoldConfig, PushFoldSolution,
    PushFoldValues, Solution, SpotConfig, TreeEstimate, check_node_path, estimate, parse_cards,
    solve_observed, solve_push_fold,
};
use serde::{Deserialize, Serialize};

/// Windows 기본 할당자로는 풀이가 몇 배 느려진다.
#[cfg(windows)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let is_option = |arg: &OsString| arg.to_string_lossy().starts_with("--");
    let result = match args.as_slice() {
        [option, stack] if option == "--push-fold" => run_push_fold(&stack.to_string_lossy()),
        [option, stack, rest @ ..] if option == "--preflop" => {
            match preflop_options(stack.to_string_lossy().into_owned(), rest) {
                Some(options) => preflop_json::run(&options),
                None => return usage(),
            }
        }
        [option, path] if option == "--estimate" => run(Path::new(path), Output::Estimate),
        [option, node, path] if option == "--node" => match node.to_str() {
            Some(node) => run(Path::new(path), Output::Node(node)),
            None => return usage(),
        },
        [path] if !is_option(path) => run(Path::new(path), Output::Root),
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("오류: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `--preflop <스택>` 뒤의 옵션을 읽는다. 모르는 옵션이거나 짝이 맞지 않으면 `None`이다.
fn preflop_options(stack: String, args: &[OsString]) -> Option<preflop_json::Options<'_>> {
    let mut options = preflop_json::Options {
        stack,
        folder: None,
        estimate: false,
        flop_target: None,
        max_rounds: None,
        gpu: false,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || Some(args.next()?.to_string_lossy().into_owned());
        match arg.to_str()? {
            "--flop-target" => options.flop_target = Some(value()?),
            "--max-rounds" => options.max_rounds = Some(value()?),
            "--solve-flops" => options.folder = Some(Path::new(args.next()?)),
            "--estimate" => options.estimate = true,
            "--gpu" => options.gpu = true,
            _ => return None,
        }
    }
    // 목표와 바퀴 수, 그래픽카드는 플랍을 풀 때만 뜻이 있다.
    let solves_flops = options.folder.is_some() || options.estimate;
    let only_for_flops =
        options.flop_target.is_some() || options.max_rounds.is_some() || options.gpu;
    (solves_flops || !only_for_flops).then_some(options)
}

/// 무엇을 출력할지.
enum Output<'a> {
    /// 루트 노드 결과와 exploitability, 성능 지표.
    Root,
    /// 액션 경로로 지정한 노드의 결과만.
    Node(&'a str),
    /// 풀지 않고 트리 크기만.
    Estimate,
}

fn usage() -> ExitCode {
    eprintln!("사용법: gto-solver [--estimate | --node <액션 경로>] <설정 파일.json>");
    eprintln!("        gto-solver --push-fold <시작 스택(bb)>");
    eprintln!("        gto-solver --preflop <시작 스택(bb)> [--estimate]");
    eprintln!("                   [--solve-flops <저장 폴더>] [--flop-target <비율>]");
    eprintln!("                   [--max-rounds <바퀴 수>] [--gpu]");
    ExitCode::from(2)
}

/// 개발 기기에서 스팟 하나가 쓸 수 있는 메모리.
const MEMORY_BUDGET: u64 = 6 << 30;

fn run(path: &Path, output: Output) -> Result<(), Box<dyn Error>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("설정 파일 {}을(를) 읽지 못했습니다: {e}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let config: ConfigJson = serde_json::from_str(text)
        .map_err(|e| format!("설정 파일의 JSON 내용이 잘못됐습니다: {e}"))?;
    let spot = config.into_spot()?;
    let tree = estimate(&spot)?;
    report_estimate(&tree);
    // 오타 하나 때문에 다 푼 결과를 버리지 않도록 경로를 먼저 확인한다.
    if let Output::Node(node) = output {
        check_node_path(&spot, node)??;
    }
    if let Output::Estimate = output {
        return print_json(&EstimateJson::from(tree));
    }
    let mut display = progress_line::Display::start(spot.target_exploitability, &spot.board);
    let solution = solve_observed(&spot, |event| display.show(event));
    display.finish();
    let solution = solution?;
    match output {
        Output::Node(node) => print_json(&NodeJson::from(solution.node_at(node)?)),
        _ => print_json(&OutputJson::new(&solution, &tree)),
    }
}

/// 시작 스택이 `stack`bb인 2인 올인·폴드 게임을 푼다.
fn run_push_fold(stack: &str) -> Result<(), Box<dyn Error>> {
    let starting_stack = stack
        .parse()
        .map_err(|_| format!("시작 스택은 숫자(bb)여야 합니다: '{stack}'"))?;
    let solution = solve_push_fold(&PushFoldConfig {
        starting_stack,
        ..PushFoldConfig::default()
    })?;
    let _ = writeln!(
        std::io::stderr(),
        "반복 {}: exploitability {:.6}% (시작 팟 대비)",
        solution.iterations,
        solution.values.exploitability * 100.0
    );
    print_json(&PushFoldJson::new(starting_stack, &solution))
}

/// 풀이를 시작하기 전에 트리 크기를 표준 오류에 알린다.
fn report_estimate(tree: &TreeEstimate) {
    let mut stderr = std::io::stderr();
    let gigabytes = tree.memory_bytes as f64 / (1u64 << 30) as f64;
    let _ = writeln!(
        stderr,
        "노드 {}개(결정 {}개), 예상 메모리 {gigabytes:.2}GB",
        tree.nodes, tree.decision_nodes
    );
    if tree.memory_bytes > MEMORY_BUDGET {
        let _ = writeln!(
            stderr,
            "경고: 예상 메모리가 예산 {}GB를 넘습니다",
            MEMORY_BUDGET >> 30
        );
    }
}

fn print_json(value: &impl Serialize) -> Result<(), Box<dyn Error>> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}

/// 설정 파일. 생략한 항목은 라이브러리의 기본값을 쓴다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigJson {
    board: String,
    oop_range: String,
    ip_range: String,
    starting_pot: f64,
    effective_stack: f64,
    /// `"oop"` 또는 `"ip"`.
    previous_aggressor: Option<PlayerJson>,
    #[serde(default)]
    bet_tree: BetTreeJson,
    target_exploitability: Option<f64>,
    max_iterations: Option<u32>,
    /// 0이거나 생략하면 논리 코어 수만큼 쓴다.
    threads: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PlayerJson {
    Oop,
    Ip,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct BetTreeJson {
    flop: Option<Vec<BetSizeJson>>,
    turn: Option<Vec<BetSizeJson>>,
    river: Option<Vec<BetSizeJson>>,
    raise_sizes: Option<Vec<f64>>,
    raise_cap: Option<u32>,
    donk_bet: Option<bool>,
    all_in_threshold: Option<f64>,
}

/// 팟 대비 비율(숫자) 또는 `"allin"`.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "벳 크기는 팟 대비 비율(숫자)이나 \"allin\"이어야 합니다"
)]
enum BetSizeJson {
    Pot(f64),
    AllIn(AllInJson),
}

#[derive(Deserialize)]
enum AllInJson {
    #[serde(rename = "allin")]
    AllIn,
}

impl ConfigJson {
    fn into_spot(self) -> Result<SpotConfig, String> {
        let defaults = SpotConfig::default();
        let spot = SpotConfig {
            board: parse_cards(&self.board).map_err(|e| format!("board: {e}"))?,
            oop_range: self
                .oop_range
                .parse()
                .map_err(|e| format!("oop_range: {e}"))?,
            ip_range: self
                .ip_range
                .parse()
                .map_err(|e| format!("ip_range: {e}"))?,
            starting_pot: self.starting_pot,
            effective_stack: self.effective_stack,
            previous_aggressor: self.previous_aggressor.map(|player| match player {
                PlayerJson::Oop => Player::Oop,
                PlayerJson::Ip => Player::Ip,
            }),
            bet_tree: self.bet_tree.into_bet_tree(),
            target_exploitability: self
                .target_exploitability
                .unwrap_or(defaults.target_exploitability),
            max_iterations: self.max_iterations.unwrap_or(defaults.max_iterations),
            threads: self.threads.unwrap_or(defaults.threads),
        };
        reject_percentages(&spot)?;
        Ok(spot)
    }
}

/// 이 값 이상의 `target_exploitability`는 %로 잘못 적은 것으로 본다.
const TARGET_EXPLOITABILITY_LIMIT: f64 = 0.05;

/// 이 값을 넘는 벳 크기는 %로 잘못 적은 것으로 본다.
const BET_SIZE_LIMIT: f64 = 10.0;

/// 비율로 적어야 할 값을 %로 적은 실수를 잡는다. 라이브러리는 이런 값도 받으므로 CLI에서만 막는다.
fn reject_percentages(spot: &SpotConfig) -> Result<(), String> {
    let target = spot.target_exploitability;
    if target >= TARGET_EXPLOITABILITY_LIMIT {
        return Err(format!(
            "target_exploitability가 너무 큽니다: {target}. 시작 팟 대비 비율이라 \
             {TARGET_EXPLOITABILITY_LIMIT}(5%)보다 작아야 합니다. 0.5%는 0.005로 적습니다"
        ));
    }
    let tree = &spot.bet_tree;
    for (street, sizes) in [
        ("flop", &tree.flop),
        ("turn", &tree.turn),
        ("river", &tree.river),
    ] {
        for &size in sizes {
            if let BetSize::Pot(fraction) = size
                && fraction > BET_SIZE_LIMIT
            {
                return Err(format!(
                    "bet_tree.{street}의 벳 크기가 너무 큽니다: {fraction}. 팟 대비 비율이라 \
                     {BET_SIZE_LIMIT}(팟의 1000%) 이하여야 합니다. 33%는 0.33으로 적습니다"
                ));
            }
        }
    }
    Ok(())
}

impl BetTreeJson {
    fn into_bet_tree(self) -> BetTree {
        let defaults = BetTree::default();
        let sizes = |given: Option<Vec<BetSizeJson>>, default: Vec<BetSize>| match given {
            Some(sizes) => sizes
                .into_iter()
                .map(|size| match size {
                    BetSizeJson::Pot(fraction) => BetSize::Pot(fraction),
                    BetSizeJson::AllIn(_) => BetSize::AllIn,
                })
                .collect(),
            None => default,
        };
        BetTree {
            flop: sizes(self.flop, defaults.flop),
            turn: sizes(self.turn, defaults.turn),
            river: sizes(self.river, defaults.river),
            raise_sizes: self.raise_sizes.unwrap_or(defaults.raise_sizes),
            raise_cap: self.raise_cap.unwrap_or(defaults.raise_cap),
            donk_bet: self.donk_bet.unwrap_or(defaults.donk_bet),
            all_in_threshold: self.all_in_threshold.unwrap_or(defaults.all_in_threshold),
        }
    }
}

#[derive(Serialize)]
struct EstimateJson {
    nodes: u64,
    decision_nodes: u64,
    estimated_memory_bytes: u64,
}

impl From<TreeEstimate> for EstimateJson {
    fn from(tree: TreeEstimate) -> EstimateJson {
        EstimateJson {
            nodes: tree.nodes,
            decision_nodes: tree.decision_nodes,
            estimated_memory_bytes: tree.memory_bytes,
        }
    }
}

#[derive(Serialize)]
struct OutputJson {
    exploitability: f64,
    iterations: u32,
    total_seconds: f64,
    seconds_per_iteration: f64,
    /// 운영체제가 알려 주지 않으면 `null`이다.
    peak_memory_bytes: Option<u64>,
    #[serde(flatten)]
    tree: EstimateJson,
    root: NodeJson,
}

#[derive(Serialize)]
struct NodeJson {
    player: String,
    actions: Vec<String>,
    /// `actions`와 같은 순서다.
    average_frequencies: Vec<f32>,
    combos: Vec<ComboJson>,
}

#[derive(Serialize)]
struct ComboJson {
    combo: String,
    weight: f32,
    reach: f32,
    /// `actions`와 같은 순서다.
    frequencies: Vec<f32>,
    /// 상대 콤보가 하나도 올 수 없는 콤보는 `ev`와 `equity`가 `null`이다.
    ev: Option<f32>,
    equity: Option<f32>,
}

impl OutputJson {
    fn new(solution: &Solution, tree: &TreeEstimate) -> OutputJson {
        OutputJson {
            exploitability: solution.exploitability(),
            iterations: solution.iterations(),
            total_seconds: solution.solve_time().as_secs_f64(),
            seconds_per_iteration: solution.iteration_time().as_secs_f64(),
            peak_memory_bytes: solution.peak_memory_bytes(),
            tree: EstimateJson::from(*tree),
            root: NodeJson::from(solution.root()),
        }
    }
}

impl From<NodeStrategy> for NodeJson {
    fn from(node: NodeStrategy) -> NodeJson {
        NodeJson {
            player: node.player.to_string(),
            actions: node.actions.iter().map(ToString::to_string).collect(),
            average_frequencies: node.average_frequencies,
            combos: node
                .combos
                .into_iter()
                .map(|combo| ComboJson {
                    combo: combo.combo.to_string(),
                    weight: combo.weight,
                    reach: combo.reach,
                    frequencies: combo.frequencies,
                    ev: combo.ev,
                    equity: combo.equity,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct PushFoldJson {
    /// 두 플레이어의 시작 스택(bb).
    starting_stack: f64,
    /// 시작 팟(1.5bb) 대비 비율.
    exploitability: f64,
    iterations: u32,
    total_seconds: f64,
    sb: PushFoldPlayerJson,
    /// 올인을 받았을 때의 결정이다.
    bb: PushFoldPlayerJson,
}

/// EV는 모두 핸드를 시작할 때의 칩을 0으로 둔 손익(bb)이다.
#[derive(Serialize)]
struct PushFoldPlayerJson {
    /// 모든 핸드의 평균 손익. BB는 SB가 폴드한 핸드도 포함한다.
    average_ev: f64,
    actions: [String; 2],
    /// `actions`와 같은 순서다.
    average_frequencies: [f64; 2],
    hand_classes: Vec<HandClassJson>,
}

#[derive(Serialize)]
struct HandClassJson {
    hand_class: String,
    /// `actions`와 같은 순서다.
    frequencies: [f64; 2],
    /// `actions`와 같은 순서다. 상대가 올인하는 일이 없으면 콜의 EV는 `null`이다.
    action_evs: [Option<f64>; 2],
}

impl PushFoldJson {
    fn new(starting_stack: f64, solution: &PushFoldSolution) -> PushFoldJson {
        let (strategy, values) = (&solution.strategy, &solution.values);
        PushFoldJson {
            starting_stack,
            exploitability: values.exploitability,
            iterations: solution.iterations,
            total_seconds: solution.solve_time.as_secs_f64(),
            sb: PushFoldPlayerJson {
                average_ev: values.sb_average_ev,
                actions: [Action::Fold, Action::AllIn].map(|action| action.to_string()),
                average_frequencies: with_fold(values.average_all_in),
                hand_classes: hand_classes(
                    &strategy.all_in,
                    PushFoldValues::SB_FOLD_EV,
                    &values.all_in_ev.map(Some),
                ),
            },
            bb: PushFoldPlayerJson {
                average_ev: values.bb_average_ev,
                actions: [Action::Fold, Action::Call].map(|action| action.to_string()),
                average_frequencies: with_fold(values.average_call),
                hand_classes: hand_classes(
                    &strategy.call,
                    PushFoldValues::BB_FOLD_EV,
                    &values.call_ev,
                ),
            },
        }
    }
}

/// 폴드하지 않는 빈도를 `[폴드, 나머지 행동]`으로 바꾼다.
fn with_fold(frequency: f64) -> [f64; 2] {
    [1.0 - frequency, frequency]
}

fn hand_classes(frequencies: &[f64], fold_ev: f64, evs: &[Option<f64>]) -> Vec<HandClassJson> {
    HandClass::all()
        .zip(frequencies)
        .zip(evs)
        .map(|((hand_class, &frequency), &ev)| HandClassJson {
            hand_class: hand_class.to_string(),
            frequencies: with_fold(frequency),
            action_evs: [Some(fold_ev), ev],
        })
        .collect()
}
