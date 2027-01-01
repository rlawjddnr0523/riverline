//! 연습에서 내린 결정의 기록.
//!
//! 결정 하나가 JSON 한 줄이고, 파일 하나에 뒤로 덧붙이기만 한다. 어떤 상황에서 약한지 세는 일은 화면이 한다.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

pub struct Records {
    file: PathBuf,
    /// 한꺼번에 적어 줄이 섞이거나, 적는 도중에 지우는 일을 막는다.
    turn: Mutex<()>,
}

/// 결정 하나.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    /// 고른 때. 1970년부터 센 초다.
    pub at: u64,
    pub place: Place,
    /// 들고 있던 패. `Ah5h`처럼 적는다.
    pub hand: String,
    /// 고른 행동. 엔진의 표기다.
    pub action: String,
    /// 가장 좋은 행동보다 평균 덜 버는 칩(bb).
    pub loss: f64,
}

/// 어디에서 내린 결정인지. `path`는 거기까지의 행동이다.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum Place {
    Preflop {
        stack: f64,
        path: String,
    },
    /// 여러 명이 앉은 테이블의 플랍 전.
    Table {
        players: u64,
        stack: f64,
        /// BB가 내는 앤티(bb). 예전 기록에는 적혀 있지 않다.
        #[serde(default)]
        ante: f64,
        path: String,
    },
    Flop {
        board: String,
        pot: f64,
        stack: f64,
        path: String,
        /// 상대가 건 칩에 답하는 자리인지.
        facing: bool,
    },
}

impl Records {
    /// 파일은 처음 적을 때 만든다.
    pub fn new(file: PathBuf) -> Records {
        Records {
            file,
            turn: Mutex::default(),
        }
    }

    pub fn add(&self, record: &Record) -> io::Result<()> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&self.file)?;
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        // 앞줄을 적다가 꺼졌으면 줄이 끝나지 않았다. 그 줄에 이어 붙지 않게 한다.
        if file.metadata()?.len() > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                line.insert(0, b'\n');
            }
        }
        file.write_all(&line)
    }

    /// 지금까지의 결정. 오래된 것부터다. 읽을 수 없는 줄은 뺀다.
    pub fn all(&self) -> io::Result<Vec<Record>> {
        let bytes = match fs::read(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            bytes => bytes?,
        };
        let lines = bytes.split(|&byte| byte == b'\n');
        Ok(lines
            .filter_map(|line| serde_json::from_slice(line).ok())
            .collect())
    }

    /// 기록을 모두 지운다.
    pub fn clear(&self) -> io::Result<()> {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(at: u64, loss: f64) -> Record {
        Record {
            at,
            place: Place::Preflop {
                stack: 10.0,
                path: "limp/raise3bb".into(),
            },
            hand: "Ah5h".into(),
            action: "fold".into(),
            loss,
        }
    }

    #[test]
    fn decisions_are_kept_until_cleared() {
        let folder = std::env::temp_dir().join(format!("solve-app-records-{}", std::process::id()));
        let file = folder.join("안쪽").join("records.jsonl");
        let records = Records::new(file.clone());
        assert_eq!(records.all().unwrap(), []);
        let first = record(1, 1.52);
        let second = Record {
            place: Place::Flop {
                board: "Ks7d2c".into(),
                pot: 2.0,
                stack: 9.0,
                path: "check/bet50".into(),
                facing: true,
            },
            ..record(2, 0.0)
        };
        records.add(&first).unwrap();
        records.add(&second).unwrap();
        let again = Records::new(file.clone());
        assert_eq!(again.all().unwrap(), [first.clone(), second.clone()]);

        // 적다 만 줄은 빼고, 다음 줄은 온전히 남는다.
        let mut broken = OpenOptions::new().append(true).open(&file).unwrap();
        broken.write_all(b"{\"at\":3,\"pla").unwrap();
        again.add(&first).unwrap();
        again.add(&second).unwrap();
        assert_eq!(
            again.all().unwrap(),
            [first.clone(), second.clone(), first, second]
        );

        again.clear().unwrap();
        assert_eq!(again.all().unwrap(), []);
        again.clear().unwrap();
        fs::remove_dir_all(folder).unwrap();
    }
}
