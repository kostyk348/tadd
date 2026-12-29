//! Integration tests: drive the real `tadterm` binary headlessly
//! (`--shot` against a mock daemon, `--demo-shot`) and validate the PPM output
//! (S1: canvas 1200×800, world of 2 panes via attach + layout + frames).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Command;
use std::thread;

use tadd_proto::{
    encode_color, AttachResult, Camera, CellDto, Evt, Frame, PaneInfo, Req, Resp, World,
};
use tadd_vt::Color;

const W: usize = 1200;
const H: usize = 800;

fn tmp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tadterm-it-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mock_frame(pane: u32, cols: usize, rows: usize, text: &str) -> Frame {
    let mut cells = vec![CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 }; cols * rows];
    let idx = |i: u8| encode_color(Color::Indexed(i));
    for (i, ch) in text.chars().enumerate() {
        if i + 2 < cols {
            cells[cols + 2 + i] = CellDto {
                ch: ch.to_string(),
                fg: idx((i as u8 + 1) % 7 + 1),
                bg: 0,
                a: if i == 1 { 1 << 0 } else { 0 },
            };
        }
    }
    // Solid blue block to assert exact palette colors survive into the PPM.
    for c in 0..4 {
        cells[3 * cols + 4 + c] = CellDto { ch: " ".into(), fg: 0, bg: idx(4), a: 0 };
    }
    Frame {
        pane,
        session: "mock".into(),
        cols: cols as u16,
        rows: rows as u16,
        cursor: [5, 7],
        cursor_visible: true,
        title: format!("mock-{pane}"),
        alt: false,
        app_cursor_keys: false,
        bracketed_paste: false,
        mouse_mode: 0,
        cursor_shape: 0,
        kitty_flags: 0,
        osc52: None,
        osc52_seq: 0,
        links: Vec::new(),
        seq: 42 + pane as u64,
        scrollback_len: 0,
        cells,
    }
}

fn mock_world() -> World {
    let pane = |id, x, y, cols, rows| PaneInfo {
        id,
        x,
        y,
        cols,
        rows,
        title: format!("pane-{id}"),
        shell: "/bin/sh".into(),
        cwd: None,
        argv: None,
        alive: true,
        exit_code: None,
        attention: false,
        cpu_pct: 5.0 * (id as f32 + 1.0),
    };
    World {
        session: "mock".into(),
        panes: vec![pane(0, 0, 0, 40, 10), pane(1, 42, 0, 40, 10)],
        camera: Camera { x: 0.0, y: -1.0, zoom: 1.0 },
        focus: Some(0),
        bookmarks: vec![],
        // S2: both panes in sync/broadcast mode -> `⇄ SYNC` badge + frame.
        broadcast: vec![0, 1],
    }
}

fn zoom_pct(stdout: &str) -> f32 {
    let after = stdout.split("zoom ").nth(1).expect("stdout has zoom");
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<f32>().unwrap_or(-1.0)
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
fn shot_against_mock_daemon_renders_2_pane_canvas() {
    let dir = tmp_dir("shot");
    let sock = dir.join("tad.sock");
    let out = dir.join("out.ppm");

    let listener = UnixListener::bind(&sock).unwrap();
    let world = mock_world();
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
        let res = AttachResult {
            frame: mock_frame(0, 40, 10, "HELLO0"),
            world: Some(world.clone()),
        };
        let resp = Resp::ok(req.id, serde_json::to_value(res).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&resp).unwrap()).unwrap();
        writer.flush().unwrap();
        // Layout event + first frame for every pane.
        let ev = Evt::new("layout", serde_json::to_value(&world).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
        let f0 = mock_frame(0, 40, 10, "HELLO0");
        let ev = Evt::new("frame", serde_json::to_value(&f0).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
        let f1 = mock_frame(1, 40, 10, "HELLO1");
        let ev = Evt::new("frame", serde_json::to_value(&f1).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
        let stats = tadd_proto::Stats {
            session: "mock".into(),
            panes: vec![
                tadd_proto::PaneStat { pane: 0, cpu_pct: 5.0 },
                tadd_proto::PaneStat { pane: 1, cpu_pct: 10.0 },
            ],
            cpu_pct: 21.0,
            mem_used_mb: 1024,
            mem_total_mb: 8192,
        };
        let ev = Evt::new("stats", serde_json::to_value(stats).unwrap());
        writeln!(writer, "{}", serde_json::to_string(&ev).unwrap()).unwrap();
        writer.flush().unwrap();
        // Drain anything else (detach) until the client closes the socket.
        let mut rest = String::new();
        let mut methods = Vec::new();
        loop {
            rest.clear();
            match reader.read_line(&mut rest) {
                Ok(0) => break,
                Ok(_) => {}
                // Client closed with unread data (detach reply) -> RST: done.
                Err(_) => break,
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

    let font = tadterm::font::Font::load(None, 16.0).expect("a font must be installed for tadterm tests");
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
    assert!(stdout.contains("1200x800"), "stdout: {stdout}");

    let data = std::fs::read(&out).expect("PPM was not created");
    let (w, h, _hdr, rgb) = parse_ppm(&data);
    assert_eq!((w, h), (W, H));
    assert_eq!(rgb.len(), W * H * 3);
    assert!(rgb.iter().any(|&b| b != 0), "PPM is all black");
    // Non-trivial content: canvas bg, HUD, amber focus border and pane text.
    let calm = tadterm::render::Theme::calm();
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
    let amber = [
        ((calm.cursor >> 16) & 0xff) as u8,
        ((calm.cursor >> 8) & 0xff) as u8,
        (calm.cursor & 0xff) as u8,
    ];
    let has = |pat: [u8; 3]| rgb.chunks_exact(3).any(|p| p == pat);
    assert!(has(bg), "pane background color missing");
    assert!(has(blue), "palette blue block missing");
    assert!(has(amber), "amber focus accent missing (HUD/borders)");
    // Broadcast world: the cyan `⇄ SYNC` badge/frame color must be present.
    let sync = [(0x2eu8), 0xc9, 0xd9];
    assert!(has(sync), "sync badge/frame color missing in --shot");
    let non_bg = rgb.chunks_exact(3).filter(|p| *p != bg).count();
    assert!(non_bg > 20_000, "too little content: {non_bg}");

    let methods = server.join().unwrap();
    assert!(methods.iter().any(|m| m == "detach"), "client should detach, got {:?}", methods);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shot_overrides_fit_makes_overview_and_zoom_keeps_size() {
    for (extra, expect_overview) in [
        (vec!["--fit"], true),
        (vec!["--zoom", "1.0"], false),
        (vec!["--camera", "-0.5,-3.0", "--zoom", "1.25"], false),
    ] {
        let dir = tmp_dir(&format!("ovr{}", extra.join("_").replace(['-', ',', '.'], "_")));
        let out = dir.join("out.ppm");
        let mut args = vec!["--demo", "--demo-shot", out.to_str().unwrap(), "--theme", "calm"];
        args.extend(extra.iter());
        let status = Command::new(env!("CARGO_BIN_EXE_tadterm")).args(&args).output().unwrap();
        assert!(
            status.status.success(),
            "demo-shot {:?} failed: {}",
            extra,
            String::from_utf8_lossy(&status.stderr)
        );
        let stdout = String::from_utf8_lossy(&status.stdout);
        let data = std::fs::read(&out).unwrap();
        let (w, h, _hdr, rgb) = parse_ppm(&data);
        assert_eq!((w, h), (W, H));
        assert!(rgb.iter().any(|&b| b != 0));
        if expect_overview {
            assert!(zoom_pct(&stdout) < 60.0, "expected overview zoom < 60%, stdout: {stdout}");
        } else {
            assert!(zoom_pct(&stdout) >= 100.0, "stdout: {stdout}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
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
fn demo_shot_writes_1200x800_ppm_for_both_themes() {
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
        assert!(
            status.stderr.is_empty(),
            "stderr must be empty: {}",
            String::from_utf8_lossy(&status.stderr)
        );
        let data = std::fs::read(&out).unwrap();
        let (w, h, _hdr, rgb) = parse_ppm(&data);
        assert_eq!((w, h), (W, H), "demo shot must be 1200x800");
        assert_eq!(data.len(), 16 + W * H * 3, "P6 header + 1200x800x3 payload");
        assert!(rgb.iter().any(|&b| b != 0));
    }
    let calm = std::fs::read(dir.join("demo-calm.ppm")).unwrap();
    let rig = std::fs::read(dir.join("demo-rig.ppm")).unwrap();
    assert_ne!(calm, rig);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_args_are_rejected() {
    for args in [
        vec!["--bogus"],
        vec!["--size", "abc"],
        vec!["--theme"],
        vec!["--zoom", "nope"],
        vec!["--camera", "1"],
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_tadterm")).args(&args).output().unwrap();
        assert!(!status.status.success(), "args {args:?} should fail");
        assert!(!status.stderr.is_empty());
    }
    let help = Command::new(env!("CARGO_BIN_EXE_tadterm")).arg("--help").output().unwrap();
    assert!(help.status.success());
    let out = String::from_utf8_lossy(&help.stdout);
    assert!(out.contains("--demo-shot"));
    assert!(out.contains("--fit"));
    assert!(out.contains("--camera"));
}
