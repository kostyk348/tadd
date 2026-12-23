//! Integration tests: drive the real `tadterm` binary headlessly
//! (`--shot` against a mock daemon, `--demo-shot`) and validate the PPM output.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use tadd_proto::{encode_color, AttachResult, CellDto, Frame, Req, Resp};
use tadd_vt::Color;
use tadterm::font::Font;
use tadterm::render::Theme;

fn tmp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tadterm-it-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mock_frame() -> Frame {
    let cols: usize = 40;
    let rows: usize = 10;
    let mut cells = vec![CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 }; cols * rows];
    let idx = |i: u8| encode_color(Color::Indexed(i));
    for (i, ch) in "HELLO".chars().enumerate() {
        cells[cols + 2 + i] = CellDto {
            ch: ch.to_string(),
            fg: idx((i as u8 + 1) % 7 + 1),
            bg: 0,
            a: if i == 1 { 1 << 0 } else { 0 },
        };
    }
    // Solid blue block to assert exact palette colors survive into the PPM.
    for c in 0..4 {
        cells[3 * cols + 4 + c] = CellDto {
            ch: " ".into(),
            fg: 0,
            bg: idx(4),
            a: 0,
        };
    }
    Frame {
        session: "mock".into(),
        cols: cols as u16,
        rows: rows as u16,
        cursor: [5, 7],
        cursor_visible: true,
        title: "mock".into(),
        alt: false,
        app_cursor_keys: false,
        bracketed_paste: false,
        seq: 42,
        scrollback_len: 0,
        cells,
    }
}

fn parse_ppm(data: &[u8]) -> (usize, usize, usize, &[u8]) {
    assert!(data.starts_with(b"P6\n"), "not a P6 PPM");
    let nl1 = data.iter().position(|&b| b == b'\n').unwrap();
    let rest = &data[nl1 + 1..];
    let nl2 = rest.iter().position(|&b| b == b'\n').unwrap();
    let dims = std::str::from_utf8(&rest[..nl2]).unwrap();
    let mut it = dims.split_whitespace();
    let w: usize = it.next().unwrap().parse().unwrap();
    let h: usize = it.next().unwrap().parse().unwrap();
    let after = nl1 + 1 + nl2 + 1;
    assert_eq!(&rest[nl2 + 1..nl2 + 5], b"255\n", "maxval line");
    let header_len = after + 4;
    assert_eq!(data.len(), header_len + w * h * 3, "PPM payload size");
    (w, h, header_len, &data[header_len..])
}

#[test]
fn shot_against_mock_daemon_writes_ppm() {
    let font = Font::load(None, 16.0).expect("a font must be installed for tadterm tests");
    let dir = tmp_dir("shot");
    let sock = dir.join("tad.sock");
    let out = dir.join("out.ppm");

    let listener = UnixListener::bind(&sock).unwrap();
    let frame = mock_frame();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        let mut line = String::new();
        // First request must be attach.
        assert!(reader.read_line(&mut line).unwrap() > 0);
        let req: Req = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(req.method, "attach");
        assert_eq!(req.params["session"], "mock");
        let resp = Resp::ok(req.id, serde_json::to_value(AttachResult { frame }).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
        writer.flush().unwrap();
        // Drain anything else (detach) until the client closes the socket.
        let mut rest = String::new();
        let mut methods = Vec::new();
        loop {
            rest.clear();
            if reader.read_line(&mut rest).unwrap() == 0 {
                break;
            }
            if let Ok(r) = serde_json::from_str::<Req>(rest.trim()) {
                let ok = Resp::ok(r.id, serde_json::json!({}));
                let _ = writeln!(writer, "{}", serde_json::to_string(&ok).unwrap());
                let _ = writer.flush();
                methods.push(r.method);
            }
        }
        methods
    });

    let status = Command::new(env!("CARGO_BIN_EXE_tadterm"))
        .args([
            "--socket",
            sock.to_str().unwrap(),
            "--session",
            "mock",
            "--font",
            font.path.to_str().unwrap(),
            "--theme",
            "calm",
            "--shot",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&status.stderr);
    assert!(
        status.status.success(),
        "tadterm --shot failed: status={:?} stderr={}",
        status.status,
        stderr
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("wrote"), "stdout: {stdout}");

    let data = std::fs::read(&out).expect("PPM was not created");
    let (w, h, _hdr, rgb) = parse_ppm(&data);
    assert_eq!(w, 40 * font.cell_w as usize);
    assert_eq!(h, 10 * font.cell_h as usize);
    assert_eq!(rgb.len(), w * h * 3);
    assert!(rgb.iter().any(|&b| b != 0), "PPM is all black");
    // Background (0x101214) and the blue swatch (palette index 4 = 0x61afef) survive.
    let calm = Theme::calm();
    let bg = [
        ((calm.bg >> 16) & 0xff) as u8,
        ((calm.bg >> 8) & 0xff) as u8,
        (calm.bg & 0xff) as u8,
    ];
    let blue = [
        ((calm.palette[4] >> 16) & 0xff) as u8,
        ((calm.palette[4] >> 8) & 0xff) as u8,
        (calm.palette[4] & 0xff) as u8,
    ];
    let has = |pat: [u8; 3]| rgb.chunks_exact(3).any(|p| p == pat);
    assert!(has(bg), "background color missing");
    assert!(has(blue), "palette blue block missing");
    // The mock frame has text: foreground differs from background somewhere.
    assert!(rgb.chunks_exact(3).any(|p| p != bg));

    let methods = server.join().unwrap();
    assert!(methods.iter().any(|m| m == "detach"), "client should detach, got {:?}", methods);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shot_reports_missing_socket_as_error() {
    let dir = tmp_dir("nosock");
    let out = dir.join("out.ppm");
    let status = Command::new(env!("CARGO_BIN_EXE_tadterm"))
        .args([
            "--socket",
            dir.join("missing.sock").to_str().unwrap(),
            "--shot",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(!out.exists());
    assert!(String::from_utf8_lossy(&status.stderr).contains("tadterm:"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn demo_shot_writes_ppm_for_both_themes() {
    let dir = tmp_dir("demo");
    for theme in ["calm", "rig"] {
        let out: PathBuf = dir.join(format!("demo-{theme}.ppm"));
        let status = Command::new(env!("CARGO_BIN_EXE_tadterm"))
            .args(["--theme", theme, "--demo-shot", out.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "demo-shot {theme} failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
        assert!(status.stderr.is_empty(), "stderr must be empty: {}", String::from_utf8_lossy(&status.stderr));
        let data = std::fs::read(&out).unwrap();
        let (w, h, _hdr, rgb) = parse_ppm(&data);
        assert!(w > 400 && h > 300, "unexpected demo size {w}x{h}");
        assert!(rgb.iter().any(|&b| b != 0));
    }
    let calm = std::fs::read(dir.join("demo-calm.ppm")).unwrap();
    let rig = std::fs::read(dir.join("demo-rig.ppm")).unwrap();
    assert_ne!(calm, rig);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_args_are_rejected() {
    for args in [vec!["--bogus"], vec!["--size", "abc"], vec!["--theme"]] {
        let status = Command::new(env!("CARGO_BIN_EXE_tadterm")).args(&args).output().unwrap();
        assert!(!status.status.success(), "args {args:?} should fail");
        assert!(!status.stderr.is_empty());
    }
    let help = Command::new(env!("CARGO_BIN_EXE_tadterm")).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--demo-shot"));
}

#[allow(dead_code)]
fn _p(_: &Path) {}
