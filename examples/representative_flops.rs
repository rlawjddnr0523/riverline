//! 대표 플랍 30개와 100개를 다시 골라 `data/representative_flops_{30,100}.txt`에 쓴다.
//! `cargo run --release --example representative_flops`
//!
//! 저장소의 파일은 수트 구성과 페어의 비율을 전체에 맞춰 고른 것이다.
//!
//! 옵션:
//! - `--no-balance`: 비율을 맞추지 않고 고른다. 저장된 파일을 덮어쓰지 않도록 `--out`이 있어야 한다.
//! - `--threads N`: 없으면 코어 수만큼 쓴다. 결과는 스레드 수와 무관하다.
//! - `--cache 경로`: 플랍별로 센 값(약 400MB)을 저장해 두고 다음에 다시 쓴다.
//! - `--out 폴더`: `data` 대신 쓸 폴더. 없으면 만든다.
//! - `--baseline N`: 무작위로 N번 뽑은 것과 비교한다. 기본 1,000번이고 0이면 건너뛴다.
//! - `--sample N`: 플랍 N개를 세는 시간만 재고 끝낸다.

use std::fmt::Write;
use std::path::PathBuf;
use std::time::Instant;

use gto_solver::{
    Card, FlopEquities, FlopList, FlopSearch, SelectedFlop, canonical_flops, flop_error,
    optimize_flop_weights, select_flops,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut balance = true;
    let mut threads = 0;
    let mut cache: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut baseline = 1_000;
    let mut sample = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg}에 값이 필요합니다"));
        match arg.as_str() {
            "--no-balance" => balance = false,
            "--threads" => threads = value()?.parse()?,
            "--cache" => cache = Some(value()?.into()),
            "--out" => out = Some(value()?.into()),
            "--baseline" => baseline = value()?.parse()?,
            "--sample" => sample = Some(value()?.parse::<usize>()?),
            _ => return Err(format!("모르는 옵션: {arg}").into()),
        }
    }

    // 세기 전에 거절해야 오래 기다린 뒤에 실패하지 않는다.
    let out = match out {
        Some(folder) => {
            std::fs::create_dir_all(&folder)?;
            folder
        }
        None if balance || sample.is_some() => {
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/data"))
        }
        None => return Err("--no-balance에는 --out 폴더가 필요합니다".into()),
    };

    let flops = canonical_flops();
    if let Some(count) = sample {
        let chosen: Vec<_> = flops
            .iter()
            .copied()
            .step_by(flops.len() / count)
            .take(count)
            .collect();
        let start = Instant::now();
        FlopEquities::compute(&chosen, threads);
        let seconds = start.elapsed().as_secs_f64();
        println!(
            "플랍 {count}개 {seconds:.1}초, 전체 {}개는 약 {:.0}초",
            flops.len(),
            seconds * flops.len() as f64 / count as f64
        );
        return Ok(());
    }

    let start = Instant::now();
    let equities = match &cache {
        Some(path) if path.exists() => FlopEquities::from_bytes(&flops, &std::fs::read(path)?)
            .ok_or("저장해 둔 파일의 크기가 다릅니다. 지우고 다시 실행하세요.")?,
        _ => {
            let equities = FlopEquities::compute(&flops, threads);
            if let Some(path) = &cache {
                std::fs::write(path, equities.to_bytes())?;
            }
            equities
        }
    };
    println!("플랍별 승률: {:.1}초", start.elapsed().as_secs_f64());

    for list in [FlopList::Thirty, FlopList::Hundred] {
        let start = Instant::now();
        let search = FlopSearch {
            balance,
            threads,
            ..FlopSearch::saved(list)
        };
        let count = search.count;
        let selected = select_flops(&equities, &search);
        println!(
            "\n== 대표 플랍 {count}개 (비율 {}) 탐색 {:.1}초",
            if balance { "맞춤" } else { "안 맞춤" },
            start.elapsed().as_secs_f64()
        );
        report(&equities, &selected);
        if baseline > 0 {
            compare_with_random(&equities, count, baseline);
        }

        let mut text = format!(
            "# 대표 플랍 {count}개와 가중치. 손으로 고치지 않는다.\n\
             # cargo run --release --example representative_flops{}\n",
            if balance {
                ""
            } else {
                " -- --no-balance --out 폴더"
            }
        );
        for flop in &selected {
            let [a, b, c] = equities.flops()[flop.flop].0;
            writeln!(text, "{a}{b}{c} {}", flop.weight)?;
        }
        let path = out.join(format!("representative_flops_{count}.txt"));
        std::fs::write(&path, text)?;
        println!("{}에 썼습니다.", path.display());
    }
    Ok(())
}

/// 수트 구성(레인보우, 투톤, 모노톤)과 랭크 구성(페어 없음, 페어, 트립스)의 번호.
fn shape(cards: [Card; 3]) -> (usize, usize) {
    let distinct = |values: [u8; 3]| {
        let [a, b, c] = values;
        1 + usize::from(b != a) + usize::from(c != a && c != b)
    };
    (
        3 - distinct(cards.map(Card::suit)),
        3 - distinct(cards.map(Card::rank)),
    )
}

fn report(equities: &FlopEquities, selected: &[SelectedFlop]) {
    let error = flop_error(equities, selected);
    let (a, b) = error.worst;
    println!(
        "RMS {:.4}%p, 가장 큰 차이 {:.3}%p ({a} 대 {b})",
        100.0 * error.rms,
        100.0 * error.max
    );
    let weights = selected.iter().map(|s| s.weight);
    println!(
        "가중치 최대 {:.4}, 최소 {:.5}, 합 {:.12}",
        weights.clone().fold(0.0, f64::max),
        weights.clone().fold(1.0, f64::min),
        weights.sum::<f64>()
    );

    let (mut suits, mut ranks) = ([0.0; 3], [0.0; 3]);
    let (mut all_suits, mut all_ranks) = ([0.0; 3], [0.0; 3]);
    for flop in selected {
        let (suit, rank) = shape(equities.flops()[flop.flop].0);
        suits[suit] += flop.weight;
        ranks[rank] += flop.weight;
    }
    for &(cards, count) in equities.flops() {
        let (suit, rank) = shape(cards);
        all_suits[suit] += f64::from(count) / 22_100.0;
        all_ranks[rank] += f64::from(count) / 22_100.0;
    }
    for (name, got, whole) in [
        ("레인보우", suits[0], all_suits[0]),
        ("투톤", suits[1], all_suits[1]),
        ("모노톤", suits[2], all_suits[2]),
        ("페어 없음", ranks[0], all_ranks[0]),
        ("페어", ranks[1], all_ranks[1]),
        ("트립스", ranks[2], all_ranks[2]),
    ] {
        println!("  {name}: {:.2}% (전체 {:.2}%)", 100.0 * got, 100.0 * whole);
    }
}

/// 후보를 고르게 뽑아, 전체에서의 비중을 가중치로 쓴 것과 가중치를 최적화한 것의 RMS를 잰다.
fn compare_with_random(equities: &FlopEquities, count: usize, trials: usize) {
    // 결과가 늘 같도록 시드를 고정한 SplitMix64.
    let mut state = 1u64;
    let mut random = move |n: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    let (mut by_share, mut optimized) = (Vec::new(), Vec::new());
    for _ in 0..trials {
        let mut pool: Vec<usize> = (0..equities.flops().len()).collect();
        for at in 0..count {
            let other = at + random(pool.len() - at);
            pool.swap(at, other);
        }
        pool.truncate(count);

        let share = |&flop: &usize| f64::from(equities.flops()[flop].1);
        let total: f64 = pool.iter().map(share).sum();
        let rms = |weights: Vec<f64>| {
            let selected: Vec<SelectedFlop> = pool
                .iter()
                .zip(weights)
                .map(|(&flop, weight)| SelectedFlop { flop, weight })
                .collect();
            flop_error(equities, &selected).rms
        };
        by_share.push(rms(pool.iter().map(|f| share(f) / total).collect()));
        optimized.push(rms(optimize_flop_weights(equities, &pool, false)));
    }
    println!("무작위 {trials}번:");
    for (name, mut values) in [("비중 가중치", by_share), ("가중치 최적화", optimized)] {
        values.sort_by(f64::total_cmp);
        println!(
            "  {name}: RMS 중앙값 {:.4}%p, 최솟값 {:.4}%p",
            100.0 * values[values.len() / 2],
            100.0 * values[0]
        );
    }
}
