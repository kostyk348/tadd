//! Daemon-side latency probe: send-line -> output visible in snapshot.
//! Spawns the real `tadd` binary, sends `printf 'RESULT-%s\n' <n>` (so the
//! echoed command line does not contain the marker) and polls `snapshot`
//! until the marker is on screen. N=20, reports median/max in milliseconds.
//!
//! Ignored by default (spawns processes, timing-sensitive):
//!   cargo test -p tadd --test perf_daemon -- --ignored --nocapture

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tadd_proto::{InputParams, Req, Resp, Snapshot, SnapshotParams};

fn rpc(sock: &PathBuf, id: u64, method: &str, params: serde_json::Value) -> Resp {
    let mut stream = UnixStream::connect(sock).expect("connect daemon socket");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req = Req { id, method: method.to_string(), params };
    let mut line = serde_json::to_string(&req).unwrap();
    line.push('\n');
    stream.write_all(line.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).unwrap();
    serde_json::from_str(&resp_line).expect("Resp json")
}

#[test]
#[ignore]
fn send_line_to_snapshot_latency() {
    let tmp = std::env::temp_dir().join(format!("tadd-perf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("tadd.sock");
    let state = tmp.join("world.json");
    let bin = env!("CARGO_BIN_EXE_tadd");
    let mut child = Command::new(bin)
        .arg("--socket")
        .arg(&sock)
        .arg("--state")
        .arg(&state)
        .arg("--shell")
        .arg("/bin/sh")
        .arg("--cols")
        .arg("80")
        .arg("--rows")
        .arg("24")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tadd");
    for _ in 0..200 {
        if sock.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(sock.exists(), "daemon socket did not appear");
    std::thread::sleep(Duration::from_millis(200));

    let mut id = 1u64;
    let n = 20u32;
    let mut samples_ms: Vec<f64> = Vec::new();
    let mut json_size = 0usize;
    for k in 0..n {
        let marker = format!("RESULT-{}", 1000 + k);
        let cmd = format!("printf 'RESULT-%s\\n' {}\r", 1000 + k);
        let params = InputParams {
            session: "main".to_string(),
            pane: 0,
            data: cmd.into_bytes(),
        };
        let t0 = Instant::now();
        id += 1;
        let r = rpc(
            &sock,
            id,
            "input",
            serde_json::to_value(&params).unwrap(),
        );
        assert!(r.ok, "input rpc failed: {:?}", r.error);
        loop {
            id += 1;
            let sp = SnapshotParams {
                session: "main".to_string(),
                pane: 0,
                scrollback: false,
            };
            let resp = rpc(
                &sock,
                id,
                "snapshot",
                serde_json::to_value(&sp).unwrap(),
            );
            assert!(resp.ok, "snapshot rpc failed: {:?}", resp.error);
            let data = resp.data.unwrap();
            if json_size == 0 {
                json_size = serde_json::to_string(&data).unwrap().len();
            }
            let snap: Snapshot = serde_json::from_value(data).unwrap();
            if snap.frame.text().contains(&marker) {
                samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            if t0.elapsed() > Duration::from_secs(10) {
                panic!("marker {marker} never appeared");
            }
        }
    }

    let mut sorted = samples_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    let max = *sorted.last().unwrap();
    let min = sorted[0];
    let mean = samples_ms.iter().sum::<f64>() / samples_ms.len() as f64;
    println!(
        "PERF_DAEMON_LATENCY n={n} median_ms={median:.2} max_ms={max:.2} mean_ms={mean:.2} min_ms={min:.2} snapshot_json_bytes={json_size}"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&tmp);

    assert!(max < 2000.0, "max latency {max} ms");
}
