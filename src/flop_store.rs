//! 플랍 풀이 결과의 저장과 재개.
//!
//! 되풀이([`crate::iteration`])는 여러 시간이 걸려 플랍 하나를 풀 때마다 파일로 남긴다. 파일에는
//! 어떤 스팟을 풀었는지를 함께 적어, 다시 읽을 때 지금 풀려는 스팟과 다르면 쓰지 않는다. 값은 비트
//! 그대로 적으므로 이어서 한 계산의 결과는 한 번에 한 것과 같다.
//!
//! 이름이 다른 파일에 모두 쓴 뒤 이름을 바꾸므로, 쓰는 도중에 멈춰도 반쯤 쓴 파일을 읽지 않는다.
//!
//! 스팟에는 앞 바퀴의 프리플랍 풀이에서 나온 레인지가 비트 그대로 들어간다. 운영체제마다 `powf`의
//! 끝자리가 다를 수 있어, Mac에서 하던 계산을 Windows에서 이어 하면 다른 스팟으로 보고 거절할 수
//! 있다.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::class_values::{ClassPairValue, ClassValues};
use crate::hand_class::HandClass;
use crate::iteration::FlopSolver;
use crate::spot::{Player, SpotConfig};

/// 파일의 맨 앞. 형식이나 엔진의 결과가 바뀌면 숫자를 올린다.
const MAGIC: &[u8] = b"riverline flop values 1\n";
const CELLS: usize = HandClass::COUNT * HandClass::COUNT;

/// 플랍 하나를 푼 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct FlopResult {
    /// IP(SB)의 값.
    pub values: ClassValues,
    /// 시작 팟 대비 비율.
    pub exploitability: f64,
    pub iterations: u32,
    /// 풀이와 가치 계산에 걸린 시간(초).
    pub seconds: f64,
}

/// 저장된 파일을 읽거나 쓰지 못한 이유.
#[derive(Debug)]
pub enum FlopStoreError {
    Io {
        path: PathBuf,
        error: io::Error,
    },
    /// 파일의 내용이 깨졌거나 이 프로그램의 형식이 아니다.
    Damaged(PathBuf),
    /// 다른 설정이나 다른 레인지, 다른 방법으로 푼 결과다.
    DifferentSpot(PathBuf),
}

impl fmt::Display for FlopStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlopStoreError::Io { path, error } => {
                write!(
                    f,
                    "{}을(를) 읽거나 쓰지 못했습니다: {error}",
                    path.display()
                )
            }
            FlopStoreError::Damaged(path) => write!(
                f,
                "저장된 결과 {}이(가) 깨졌습니다. 지우고 다시 실행하면 그 플랍만 다시 풉니다",
                path.display()
            ),
            FlopStoreError::DifferentSpot(path) => write!(
                f,
                "저장된 결과 {}은(는) 다른 조건으로 푼 것입니다. 설정이 다르면 다른 폴더를 쓰십시오",
                path.display()
            ),
        }
    }
}

impl std::error::Error for FlopStoreError {}

/// `path`에 저장된 결과를 읽는다. 파일이 없으면 `None`이다.
pub(crate) fn load(
    path: &Path,
    spot: &SpotConfig,
    solver: FlopSolver,
) -> Result<Option<FlopResult>, FlopStoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            let path = path.to_path_buf();
            return Err(FlopStoreError::Io { path, error });
        }
    };
    let damaged = || FlopStoreError::Damaged(path.to_path_buf());
    let (found, result) = decode(&bytes, spot).ok_or_else(damaged)?;
    if found != fingerprint(spot, solver) {
        return Err(FlopStoreError::DifferentSpot(path.to_path_buf()));
    }
    Ok(Some(result))
}

/// `path`에 결과를 저장한다. 폴더가 없으면 만든다.
pub(crate) fn save(
    path: &Path,
    spot: &SpotConfig,
    solver: FlopSolver,
    result: &FlopResult,
) -> Result<(), FlopStoreError> {
    let write = || -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let unfinished = path.with_extension("tmp");
        let mut file = File::create(&unfinished)?;
        file.write_all(&encode(fingerprint(spot, solver), result))?;
        file.sync_all()?;
        drop(file);
        fs::rename(&unfinished, path)
    };
    write().map_err(|error| FlopStoreError::Io {
        path: path.to_path_buf(),
        error,
    })
}

/// 스팟의 조건 전체와 푼 방법을 줄인 수. 결과에 영향을 주지 않는 스레드 수는 뺀다.
fn fingerprint(spot: &SpotConfig, solver: FlopSolver) -> u64 {
    let spot = SpotConfig {
        threads: 0,
        ..spot.clone()
    };
    let mut text = format!("{spot:?}");
    match solver {
        // 방법을 구분하기 전에 저장한 파일도 그대로 읽는다.
        FlopSolver::Cpu => {}
        FlopSolver::Gpu => text.push_str(" gpu"),
    }
    checksum(text.as_bytes())
}

/// FNV-1a.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn encode(fingerprint: u64, result: &FlopResult) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend(fingerprint.to_le_bytes());
    bytes.extend(result.exploitability.to_le_bytes());
    bytes.extend(result.iterations.to_le_bytes());
    bytes.extend(result.seconds.to_le_bytes());
    for ip in HandClass::all() {
        for oop in HandClass::all() {
            let cell = result.values.get(ip, oop);
            bytes.extend(cell.pairs.to_le_bytes());
            // 값이 없는 칸은 NaN으로 적는다. 값은 언제나 유한하다.
            bytes.extend(cell.ev.unwrap_or(f64::NAN).to_le_bytes());
        }
    }
    bytes.extend(checksum(&bytes).to_le_bytes());
    bytes
}

/// 푼 스팟의 지문과 결과. 형식이 다르거나 내용이 깨졌으면 `None`이다.
fn decode(bytes: &[u8], spot: &SpotConfig) -> Option<(u64, FlopResult)> {
    let (content, sum) = bytes.split_last_chunk()?;
    if checksum(content) != u64::from_le_bytes(*sum) {
        return None;
    }
    let mut rest = content.strip_prefix(MAGIC)?;
    let fingerprint = u64::from_le_bytes(take(&mut rest)?);
    let exploitability = f64::from_le_bytes(take(&mut rest)?);
    let iterations = u32::from_le_bytes(take(&mut rest)?);
    let seconds = f64::from_le_bytes(take(&mut rest)?);
    let mut cells = Vec::with_capacity(CELLS);
    for _ in 0..CELLS {
        let pairs = u32::from_le_bytes(take(&mut rest)?);
        let ev = f64::from_le_bytes(take(&mut rest)?);
        cells.push(ClassPairValue {
            pairs,
            ev: (!ev.is_nan()).then_some(ev),
        });
    }
    let values = ClassValues::from_fn(
        Player::Ip,
        spot.starting_pot,
        spot.effective_stack,
        |ip, oop| cells[ip.index() * HandClass::COUNT + oop.index()],
    );
    let result = FlopResult {
        values,
        exploitability,
        iterations,
        seconds,
    };
    rest.is_empty().then_some((fingerprint, result))
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (taken, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*taken)
}
