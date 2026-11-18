//! The headless dump must keep producing the JSONL of the Python oracle.
//!
//! The `t` field is a monotonic timestamp and is dropped before the
//! comparison; every other field must match the golden records.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../testdata")
        .join(name)
}

fn read_records(path: &PathBuf) -> Vec<Value> {
    let text = std::fs::read_to_string(path).expect("read golden records");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).expect("valid JSON record");
            record.as_object_mut().expect("record object").remove("t");
            record
        })
        .collect()
}

fn close_enough(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(x), Some(y)) = (x.as_f64(), y.as_f64()) {
                (x - y).abs() <= 1e-9
            } else {
                x == y
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| close_enough(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter().all(|(key, value)| {
                    y.get(key).is_some_and(|other| close_enough(value, other))
                })
        }
        _ => a == b,
    }
}

fn check(fixture: &str, golden: &str) {
    let output = std::env::temp_dir().join(format!("tmap-dump-parity-{golden}.jsonl"));
    let child = Command::new(env!("CARGO_BIN_EXE_tmap-dump"))
        .args([
            "--dump",
            output.to_str().unwrap(),
            "--mock",
            testdata(fixture).to_str().unwrap(),
            "--capture",
            "ss",
            "--poll-ms",
            "50",
            "--no-anchor",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the dump");
    thread::sleep(Duration::from_millis(1500));
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let result = child.wait_with_output().expect("wait for the dump");
    assert!(result.status.success(), "dump failed: {:?}", result.status);

    let expected = read_records(&testdata(&format!("golden/dump-{golden}.jsonl")));
    let actual = read_records(&output);
    assert!(!expected.is_empty(), "the golden dump is empty");
    assert_eq!(actual.len(), expected.len(), "record count differs");
    for (index, (want, got)) in expected.iter().zip(&actual).enumerate() {
        assert!(
            close_enough(want, got),
            "record {index}:\n  golden: {want}\n  rust:   {got}"
        );
    }
}

#[test]
fn dump_matches_the_mock_fixture() {
    check("mock.jsonl", "mock");
}

#[test]
fn dump_matches_the_low_traffic_fixture() {
    check("low_traffic.jsonl", "low_traffic");
}
