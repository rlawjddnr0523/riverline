//! 리버를 그래픽카드에서 계산하는 시험판(이슈 #31)을 재고 CPU 풀이와 비교한다.
//!
//! ```text
//! cargo run --release --features gpu --example gpu_trial -- solve-gpu base
//! ```

#[cfg(not(all(any(windows, target_os = "macos"), feature = "gpu")))]
fn main() {
    eprintln!("Windows나 macOS에서 --features gpu로 빌드해야 합니다");
}

#[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
fn main() -> std::process::ExitCode {
    match trial::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("오류: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// 엔진의 실행 파일과 같은 할당자로 잰다.
#[cfg(windows)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
mod trial {
    use std::error::Error;
    use std::path::Path;
    use std::time::Instant;

    use gto_solver::gpu::{self, GpuReport, Tuning};
    use gto_solver::{
        Card, ClassValues, DEFAULT_MIN_WEIGHT, FlopEntry, FlopSolver, HandClass, IterationConfig,
        IterationEvent, IterationReport, Player, PreflopFlop, Progress, RepresentativeFlop,
        Solution, SpotConfig, average_ev_change, flop_value_spot, iterate, parse_cards, solve_flop,
        solve_flop_on_gpu, solve_observed,
    };

    const USAGE: &str = "사용법: gpu_trial <명령> <스팟> [옵션]
명령: solve-cpu, solve-gpu, tables <반복 횟수>, step <반복 횟수>, check, equity, class-values
      iterate <시작 스택> <저장 폴더>: 모노톤 플랍으로 줄인 프리플랍 되풀이를 두 쪽에서 돌려 비교
스팟: tiny, base, monotone, twotone, paired, 25bb, 3bet,
      raise<팟>x<스택>:<플랍>, limp<팟>x<스택>:<플랍>
      (프리플랍 계산에서 푸는 스팟. 모든 콤보와 줄인 벳 트리, 레이즈-콜이나 림프-체크 다음)
옵션: --target <비율> --iterations <최대 반복> --threads <수> --group <수> --lanes <수>
      --timed --dump <파일> --verify --quiet
      --sides <쪽>,<쪽>: class-values에서 비교할 두 풀이. cpu나 gpu이고, cpu:620처럼 반복 횟수를
      정할 수 있다. nudged는 OOP의 72o 가중치만 백만분의 일 줄인 cpu다. 기본은 gpu,cpu";

    const RANGE: &str = "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,ATo+,KJo+,QJo";
    struct Options {
        target: Option<f64>,
        iterations: Option<u32>,
        threads: usize,
        tuning: Tuning,
        quiet: bool,
        sides: String,
    }

    pub(super) fn run() -> Result<(), Box<dyn Error>> {
        let mut words = std::env::args().skip(1).peekable();
        let (Some(command), Some(name)) = (words.next(), words.next()) else {
            return Err(USAGE.into());
        };
        if command == "iterate" {
            let folder = words.next().ok_or(USAGE)?;
            return iterations(name.parse()?, Path::new(&folder));
        }
        let count = words
            .next_if(|word| !word.starts_with("--"))
            .map(|word| word.parse::<u32>())
            .transpose()?;
        let mut options = Options {
            target: None,
            iterations: None,
            threads: 0,
            tuning: Tuning::default(),
            quiet: false,
            sides: "gpu,cpu".into(),
        };
        while let Some(word) = words.next() {
            let mut value = || words.next().ok_or(USAGE);
            match word.as_str() {
                "--target" => options.target = Some(value()?.parse()?),
                "--iterations" => options.iterations = Some(value()?.parse()?),
                "--threads" => options.threads = value()?.parse()?,
                "--group" => options.tuning.group = Some(value()?.parse()?),
                "--lanes" => options.tuning.lanes = Some(value()?.parse()?),
                "--timed" => options.tuning.timed = true,
                "--dump" => options.tuning.dump = Some(value()?.leak()),
                "--verify" => options.tuning.verify = true,
                "--quiet" => options.quiet = true,
                "--sides" => options.sides = value()?,
                _ => return Err(USAGE.into()),
            }
        }
        let mut spot = spot(&name)?;
        spot.target_exploitability = options.target.unwrap_or(0.0015);
        spot.max_iterations = options.iterations.unwrap_or(5000);
        spot.threads = options.threads;
        match command.as_str() {
            "solve-cpu" => drop(on_cpu(&spot, &options)?),
            "solve-gpu" => drop(on_gpu(&spot, &options)?),
            "tables" => tables(&spot, &options, count.unwrap_or(10), false)?,
            "step" => tables(&spot, &options, count.unwrap_or(10), true)?,
            "check" => check(&mut spot, &options)?,
            "equity" => equity(&mut spot, &options)?,
            "class-values" => class_values(&spot, &options)?,
            _ => return Err(USAGE.into()),
        }
        Ok(())
    }

    fn spot(name: &str) -> Result<SpotConfig, Box<dyn Error>> {
        for entry in [FlopEntry::RaiseCall, FlopEntry::LimpCheck] {
            let prefix = match entry {
                FlopEntry::LimpCheck => "limp",
                _ => "raise",
            };
            if let Some(name) = name.strip_prefix(prefix) {
                return full_spot(name, entry);
            }
        }
        let (board, ranges, pot, stack) = match name {
            "tiny" => ("Ks7d2c", ["TT+,AQs+", "88+,AJs+,KQs"], 5.5, 97.5),
            "base" => ("Ks7d2c", [RANGE; 2], 5.5, 97.5),
            "monotone" => ("Ks7s2s", [RANGE; 2], 5.5, 97.5),
            "twotone" => ("Ks7s2c", [RANGE; 2], 5.5, 97.5),
            "paired" => ("KsKd7c", [RANGE; 2], 5.5, 97.5),
            "25bb" => ("Ks7d2c", [RANGE; 2], 5.5, 22.5),
            "3bet" => ("Ks7d2c", [RANGE; 2], 22.0, 89.0),
            _ => return Err(USAGE.into()),
        };
        Ok(SpotConfig {
            board: parse_cards(board)?,
            oop_range: ranges[0].parse()?,
            ip_range: ranges[1].parse()?,
            starting_pot: pot,
            effective_stack: stack,
            previous_aggressor: Some(Player::Ip),
            ..SpotConfig::default()
        })
    }

    /// `4x23:Ks7d2c`처럼 적은 팟과 스택과 플랍에서, 모든 콤보를 넣어 푸는 스팟.
    fn full_spot(name: &str, entry: FlopEntry) -> Result<SpotConfig, Box<dyn Error>> {
        let (chips, flop) = name.split_once(':').ok_or(USAGE)?;
        let (pot, stack) = chips.split_once('x').ok_or(USAGE)?;
        let start = PreflopFlop {
            entry,
            path: String::new(),
            pot: pot.parse()?,
            effective_stack: stack.parse()?,
        };
        let flop: [Card; 3] = parse_cards(flop)?.try_into().map_err(|_| USAGE)?;
        let all = [1.0; HandClass::COUNT];
        Ok(flop_value_spot(
            &start,
            &all,
            &all,
            flop,
            DEFAULT_MIN_WEIGHT,
        )?)
    }

    fn observer(quiet: bool) -> impl FnMut(Progress<'_>) {
        move |event| {
            if let Progress::Checked {
                iterations,
                exploitability,
                ..
            } = event
                && !quiet
            {
                println!("  {iterations:5}회 {:.6}%", exploitability * 100.0);
            }
        }
    }

    fn on_cpu(spot: &SpotConfig, options: &Options) -> Result<Solution, Box<dyn Error>> {
        let solution = solve_observed(spot, observer(options.quiet))?;
        summary("CPU", &solution);
        Ok(solution)
    }

    fn on_gpu(spot: &SpotConfig, options: &Options) -> Result<Solution, Box<dyn Error>> {
        let (solution, report) = gpu::solve_on_gpu(spot, options.tuning, observer(options.quiet))?;
        summary("GPU", &solution);
        details(&solution, &report);
        Ok(solution)
    }

    fn summary(name: &str, solution: &Solution) {
        println!(
            "{name}: {}회, exploitability {:.6}%, 총 {:.2}초, 반복당 {:.2}ms, 최대 메모리 {:.2}GiB",
            solution.iterations(),
            solution.exploitability() * 100.0,
            solution.solve_time().as_secs_f64(),
            solution.iteration_time().as_secs_f64() * 1e3,
            solution.peak_memory_bytes().unwrap_or(0) as f64 / (1u64 << 30) as f64
        );
    }

    fn details(solution: &Solution, report: &GpuReport) {
        let iterations = f64::from(solution.iterations());
        let setup = report.setup;
        println!("  장치: {} (드라이버 {})", report.device, report.driver);
        println!(
            "  준비: 장치 {:.2}초, 보드 {:.2}초, 번역 {:.2}초, 누적값 {:.2}초",
            setup.open, setup.boards, setup.build, setup.tables
        );
        println!(
            "  반복당: 리버 {:.2}ms, 플랍·턴 {:.2}ms (그래픽카드가 계산한 시간 {:.2}ms)",
            report.river / iterations * 1e3,
            report.upper / iterations * 1e3,
            report.busy / iterations * 1e3
        );
        println!(
            "  exploitability {:.2}초, 답 가져오기 {:.2}초, 그래픽카드 메모리 {:.2}GiB",
            report.checks,
            report.download,
            report.gpu_bytes as f64 / (1u64 << 30) as f64
        );
        if let Some(verified) = report.verified {
            println!(
                "  CPU로 다시 구한 exploitability {:.6}%, 답의 검사값 {:016x}",
                verified.exploitability * 100.0,
                verified.checksum
            );
        }
    }

    fn tables(
        spot: &SpotConfig,
        options: &Options,
        count: u32,
        together: bool,
    ) -> Result<(), Box<dyn Error>> {
        let clock = Instant::now();
        let (differences, exploitabilities) =
            gpu::compare_tables(spot, options.tuning, count, together)?;
        let how = if together {
            "째만 따로 돈"
        } else {
            " 돈"
        };
        println!(
            "{count}회{how} 뒤의 누적값 차이 ({:.1}초)",
            clock.elapsed().as_secs_f64()
        );
        for (name, difference) in ["regret  ", "strategy"].iter().zip(differences) {
            println!(
                "  {name}: 최대 {:.3e}, RMS {:.3e} (값의 RMS {:.3e}, 상대 {:.2e})",
                difference.largest,
                difference.root_mean_square,
                difference.scale,
                difference.root_mean_square / difference.scale
            );
        }
        let [cpu, gpu] = exploitabilities;
        println!(
            "  exploitability: CPU {:.8}%, GPU {:.8}%, 차이 {:.2e}%p",
            cpu * 100.0,
            gpu * 100.0,
            (cpu - gpu).abs() * 100.0
        );
        Ok(())
    }

    /// 두 쪽에서 0.05%까지 풀어 `check` 노드의 EV를 비교한다(이슈 #17의 기준).
    fn check(spot: &mut SpotConfig, options: &Options) -> Result<(), Box<dyn Error>> {
        spot.target_exploitability = options.target.unwrap_or(0.0005);
        let gpu = on_gpu(spot, options)?;
        let cpu = on_cpu(spot, options)?;
        for path in ["check", ""] {
            let [cpu, gpu] = [&cpu, &gpu].map(|solution| solution.node_at(path));
            let (cpu, gpu) = (cpu?, gpu?);
            let mut differences = Vec::new();
            for (cpu, gpu) in cpu.combos.iter().zip(&gpu.combos) {
                assert_eq!(cpu.combo, gpu.combo);
                if let (Some(on_cpu), Some(on_gpu)) = (cpu.ev, gpu.ev) {
                    differences.push(f64::from(on_cpu - on_gpu).abs() / spot.starting_pot);
                }
            }
            let most = differences.iter().copied().fold(0.0, f64::max);
            let mean = differences.iter().sum::<f64>() / differences.len() as f64;
            let frequency = cpu
                .combos
                .iter()
                .zip(&gpu.combos)
                .flat_map(|(cpu, gpu)| cpu.frequencies.iter().zip(&gpu.frequencies))
                .map(|(cpu, gpu)| f64::from(cpu - gpu).abs())
                .fold(0.0, f64::max);
            println!(
                "노드 '{path}' 콤보 {}개: EV 차이 평균 {:.6}%, 최대 {:.6}% (팟 대비), 빈도 차이 최대 {:.4}%p",
                differences.len(),
                mean * 100.0,
                most * 100.0,
                frequency * 100.0
            );
            println!("  CPU 평균 빈도 {:?}", cpu.average_frequencies);
            println!("  GPU 평균 빈도 {:?}", gpu.average_frequencies);
        }
        equity(spot, options)
    }

    /// 그래픽카드의 쇼다운으로 구한 에퀴티를 CPU의 것과 비교한다. 체크만 했으므로 상대의 도달
    /// 확률은 시작 가중치이고, 루트와 `check` 노드에서 두 플레이어의 에퀴티를 하나씩 본다.
    fn equity(spot: &mut SpotConfig, options: &Options) -> Result<(), Box<dyn Error>> {
        let iterations = spot.max_iterations;
        spot.max_iterations = 1;
        let cpu = solve_observed(spot, |_| {})?;
        spot.max_iterations = iterations;
        for (player, path) in [(Player::Oop, ""), (Player::Ip, "check")] {
            let cpu = cpu.node_at(path)?;
            let gpu = gpu::equities_on_gpu(spot, options.tuning, player)?;
            assert_eq!(cpu.player, player);
            let mut most = 0.0f64;
            let mut count = 0;
            for (cpu, gpu) in cpu.combos.iter().zip(&gpu) {
                match (cpu.equity, gpu) {
                    (Some(cpu), Some(gpu)) => {
                        most = most.max((f64::from(cpu) - gpu).abs());
                        count += 1;
                    }
                    (None, None) => {}
                    _ => return Err("한쪽만 에퀴티가 없습니다".into()),
                }
            }
            println!("에퀴티 {player}: 콤보 {count}개, 차이 최대 {most:.8}");
        }
        Ok(())
    }

    /// `options.sides`의 두 풀이에서 핸드 클래스 쌍마다의 가치를 비교한다.
    fn class_values(spot: &SpotConfig, options: &Options) -> Result<(), Box<dyn Error>> {
        let values = |side: &str| -> Result<ClassValues, Box<dyn Error>> {
            let (name, iterations) = match side.split_once(':') {
                Some((name, iterations)) => (name, Some(iterations.parse()?)),
                None => (side, None),
            };
            let mut spot = spot.clone();
            if let Some(iterations) = iterations {
                spot.max_iterations = iterations;
                // 정한 횟수를 다 돌게 한다.
                spot.target_exploitability = f64::MIN_POSITIVE;
            }
            let solution = match name {
                "cpu" => on_cpu(&spot, options)?,
                "nudged" => {
                    // 반올림만큼 작은 변화가 답을 얼마나 바꾸는지 본다.
                    let hands: Vec<String> = HandClass::all()
                        .map(|class| match class.to_string().as_str() {
                            "72o" => "72o:0.999999".into(),
                            class => class.into(),
                        })
                        .collect();
                    spot.oop_range = hands.join(",").parse()?;
                    on_cpu(&spot, options)?
                }
                "gpu" => on_gpu(&spot, options)?,
                _ => return Err(USAGE.into()),
            };
            let clock = Instant::now();
            let values = solution.class_values(Player::Ip);
            println!("  가치 구하기 {:.2}초", clock.elapsed().as_secs_f64());
            Ok(values)
        };
        let (one, other) = options.sides.split_once(',').ok_or(USAGE)?;
        let (one, other) = (values(one)?, values(other)?);
        let mut differences = Vec::new();
        for ip in HandClass::all() {
            for oop in HandClass::all() {
                let [one, other] = [&one, &other].map(|values| values.get(ip, oop));
                assert_eq!(one.pairs, other.pairs);
                if let (Some(value), Some(other)) = (one.ev, other.ev) {
                    let difference = (value - other).abs() / spot.starting_pot;
                    differences.push((difference, one.pairs, ip, oop));
                }
            }
        }
        differences.sort_by(|a, b| a.0.total_cmp(&b.0));
        let pairs: u32 = differences.iter().map(|pair| pair.1).sum();
        let mean = differences.iter().map(|pair| pair.0 * f64::from(pair.1));
        let most = differences.last().ok_or("비교할 쌍이 없습니다")?;
        let at = |share: f64| differences[(share * (differences.len() - 1) as f64) as usize].0;
        println!(
            "{} 클래스 쌍 {}개: 가치 차이 평균 {:.6}%, 99% 지점 {:.6}%, 최대 {:.6}% (팟 대비, IP {} 대 OOP {})",
            options.sides,
            differences.len(),
            mean.sum::<f64>() / f64::from(pairs) * 100.0,
            at(0.99) * 100.0,
            most.0 * 100.0,
            most.2,
            most.3
        );
        Ok(())
    }

    fn flops(cards: &[&str]) -> Result<Vec<RepresentativeFlop>, Box<dyn Error>> {
        let weight = 1.0 / cards.len() as f64;
        cards
            .iter()
            .map(|cards| {
                let cards = parse_cards(cards)?.try_into().map_err(|_| USAGE)?;
                Ok(RepresentativeFlop { cards, weight })
            })
            .collect()
    }

    /// 플랍 3개로 되풀이하고 다른 4개로 확인하는 것을 두 쪽에서 돌려 비교한다. 답은 걸리는 시간과
    /// 상관없으므로 함께 돌린다.
    fn iterations(starting_stack: f64, folder: &Path) -> Result<(), Box<dyn Error>> {
        let base = IterationConfig {
            starting_stack,
            flops: flops(&["Kc9c7c", "Tc8c5c", "QcJc8c"])?,
            check_flops: flops(&["Kc3c2c", "Jc7c2c", "Kc7c4c", "7c6c5c"])?,
            ..IterationConfig::default()
        };
        let run = |flop_solver, name: &str| -> Result<IterationReport, String> {
            let config = IterationConfig {
                flop_solver,
                ..base.clone()
            };
            let solve = match flop_solver {
                FlopSolver::Cpu => solve_flop,
                FlopSolver::Gpu => solve_flop_on_gpu,
            };
            let observe = |event: IterationEvent<'_>| {
                if let IterationEvent::RoundDone(round) = event {
                    println!(
                        "{name} {}: 평균 EV 변화 {:.4}bb, 앞 전략이 잃는 양 {:.4}bb, SB {:+.4}bb, 플랍 풀이 {:.0}초",
                        round.batch,
                        round.ev_change,
                        round.self_loss_bb,
                        round.sb_average_ev,
                        round.flops.seconds
                    );
                }
            };
            iterate(&config, &folder.join(name), solve, observe).map_err(|error| error.to_string())
        };
        let (cpu, gpu) = std::thread::scope(|scope| {
            let cpu = scope.spawn(|| run(FlopSolver::Cpu, "cpu"));
            let gpu = run(FlopSolver::Gpu, "gpu");
            (cpu.join().expect("CPU 쪽이 멈췄다"), gpu)
        });
        let (cpu, gpu) = (cpu?, gpu?);
        for (name, report) in [("cpu", &cpu), ("gpu", &gpu)] {
            println!(
                "{name}: {}바퀴, 멈춤 {}, 확인에서 잃는 양 {:.4}bb",
                report.rounds.len(),
                report.converged,
                report
                    .check
                    .as_ref()
                    .map_or(f64::NAN, |check| check.loss_bb)
            );
        }
        for (round, (cpu, gpu)) in cpu.rounds.iter().zip(&gpu.rounds).enumerate() {
            println!(
                "{}바퀴의 차이: 평균 EV 변화 {:.6}bb, SB {:.6}bb",
                round + 1,
                (cpu.ev_change - gpu.ev_change).abs(),
                (cpu.sb_average_ev - gpu.sb_average_ev).abs()
            );
        }
        println!(
            "두 답의 평균 EV 차이 {:.6}bb",
            average_ev_change(&cpu.solution.values, &gpu.solution.values)
        );
        let mut most = 0.0f64;
        for entry in FlopEntry::ALL {
            let (Some(cpu), Some(gpu)) = (cpu.flop_values.get(entry), gpu.flop_values.get(entry))
            else {
                continue;
            };
            for sb in HandClass::all() {
                for bb in HandClass::all() {
                    most = most.max((cpu.sb_value(sb, bb) - gpu.sb_value(sb, bb)).abs());
                }
            }
        }
        println!("평균한 가치표의 차이 최대 {most:.6}bb");
        Ok(())
    }
}
