//! The plain-text snapshot must stay byte-identical to the Python oracle.

use std::path::PathBuf;
use std::process::Command;

fn testdata(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../testdata")
        .join(name)
}

fn check(fixture: &str, golden: &str) {
    let output = std::env::temp_dir().join(format!("tmap-snapshot-parity-{golden}.txt"));
    let result = Command::new(env!("CARGO_BIN_EXE_tmap"))
        .args([
            "--snapshot",
            output.to_str().unwrap(),
            "--mock",
            testdata(fixture).to_str().unwrap(),
            "--frames",
            "30",
            "--no-anchor",
            "--capture",
            "ss",
        ])
        .output()
        .expect("run the snapshot");
    assert!(
        result.status.success(),
        "snapshot failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = std::fs::read_to_string(&output).expect("read the snapshot");
    let expected = std::fs::read_to_string(testdata(&format!("golden/snapshot-{golden}.txt")))
        .expect("read the golden snapshot");
    assert_eq!(actual, expected, "the snapshot changed: {golden}");
}

#[test]
fn snapshot_matches_the_mock_fixture() {
    check("mock.jsonl", "mock");
}

#[test]
fn snapshot_matches_the_low_traffic_fixture() {
    check("low_traffic.jsonl", "low_traffic");
}
