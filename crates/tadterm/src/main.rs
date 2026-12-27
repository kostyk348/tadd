//! `tadterm` CLI (S1): windowed canvas client, `--demo`, `--demo-shot`, `--shot`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tadd_proto::{Camera, Frame, PaneInfo, Stats, World};

use tadterm::app::{local_hhmm, run_window, StartState};
use tadterm::canvas::{render_canvas, CanvasCache, CanvasState};
use tadterm::client::{connect_and_attach, default_socket_path, ClientMsg};
use tadterm::demo::{demo_frames, demo_stats, demo_world};
use tadterm::font::Font;
use tadterm::layout::{fit_all, zoom_center};
use tadterm::ppm::write_ppm;
use tadterm::render::Theme;

const SHOT_W: u32 = 1200;
const SHOT_H: u32 = 800;

const USAGE: &str = "\
usage: tadterm [--socket PATH] [--session main] [--font PATH] [--size PT]
               [--theme calm|rig] [--demo | --demo-shot FILE.ppm | --shot FILE.ppm]
               [--fit] [--zoom Z] [--camera X,Y]

  --socket PATH       daemon Unix socket (default: $TADD_SOCK | $XDG_RUNTIME_DIR/tadd/tadd.sock | /tmp/tadd-$UID/tadd.sock)
  --session NAME      session to attach to (default: main)
  --font PATH         TTF font file (default: $TADTERM_FONT, IBM Plex Mono, DejaVu Sans Mono, fc-match monospace)
  --size PT           base font size in px (default: 16)
  --theme calm|rig    color theme (default: calm)
  --demo              synthetic S1 world of 4 panes, no daemon (window)
  --demo-shot FILE    render the demo canvas 1200x800 to a PPM file and exit (no window)
  --shot FILE         attach, wait for layout + first frames, render canvas 1200x800 PPM and exit
  --fit               camera override: fit all panes (with margin; overview when zoom < 0.6)
  --zoom Z            camera override: set zoom (keeps viewport center)
  --camera X,Y        camera override: set top-left world cell
";

struct Override {
    fit: bool,
    zoom: Option<f32>,
    camera: Option<(f32, f32)>,
}

struct Args {
    socket: Option<PathBuf>,
    session: String,
    font: Option<String>,
    size: f32,
    theme: String,
    demo: bool,
    demo_shot: Option<PathBuf>,
    shot: Option<PathBuf>,
    ov: Override,
}

fn parse_camera(v: &str) -> Result<(f32, f32), String> {
    let mut it = v.split(',');
    let x = it.next().ok_or_else(|| format!("bad --camera: {v}"))?;
    let y = it.next().ok_or_else(|| format!("bad --camera: {v}"))?;
    if it.next().is_some() {
        return Err(format!("bad --camera: {v}"));
    }
    let x: f32 = x.trim().parse().map_err(|_| format!("bad --camera: {v}"))?;
    let y: f32 = y.trim().parse().map_err(|_| format!("bad --camera: {v}"))?;
    if !(x.is_finite() && y.is_finite()) {
        return Err(format!("bad --camera: {v}"));
    }
    Ok((x, y))
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut a = Args {
        socket: None,
        session: "main".to_string(),
        font: None,
        size: 16.0,
        theme: "calm".to_string(),
        demo: false,
        demo_shot: None,
        shot: None,
        ov: Override { fit: false, zoom: None, camera: None },
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--socket" => {
                a.socket = Some(PathBuf::from(
                    it.next().ok_or_else(|| format!("--socket requires a value\n{}", USAGE))?,
                ))
            }
            "--session" => {
                a.session = it.next().ok_or_else(|| format!("--session requires a value\n{}", USAGE))?
            }
            "--font" => {
                a.font = Some(it.next().ok_or_else(|| format!("--font requires a value\n{}", USAGE))?)
            }
            "--size" => {
                let v = it.next().ok_or_else(|| format!("--size requires a value\n{}", USAGE))?;
                a.size = v.parse::<f32>().map_err(|_| format!("bad --size: {v}"))?;
                if !(a.size.is_finite() && a.size >= 4.0) {
                    return Err(format!("bad --size: {v}"));
                }
            }
            "--theme" => {
                a.theme = it.next().ok_or_else(|| format!("--theme requires a value\n{}", USAGE))?
            }
            "--demo" => a.demo = true,
            "--demo-shot" => {
                a.demo_shot = Some(PathBuf::from(
                    it.next().ok_or_else(|| format!("--demo-shot requires a value\n{}", USAGE))?,
                ))
            }
            "--shot" => {
                a.shot = Some(PathBuf::from(
                    it.next().ok_or_else(|| format!("--shot requires a value\n{}", USAGE))?,
                ))
            }
            "--fit" => a.ov.fit = true,
            "--zoom" => {
                let v = it.next().ok_or_else(|| format!("--zoom requires a value\n{}", USAGE))?;
                let z: f32 = v.parse().map_err(|_| format!("bad --zoom: {v}"))?;
                if !(z.is_finite() && z > 0.0) {
                    return Err(format!("bad --zoom: {v}"));
                }
                a.ov.zoom = Some(z);
            }
            "--camera" => {
                let v = it.next().ok_or_else(|| format!("--camera requires a value\n{}", USAGE))?;
                a.ov.camera = Some(parse_camera(&v)?);
            }
            "-h" | "--help" => {
                print!("{}", USAGE);
                return Ok(None);
            }
            other => return Err(format!("unknown argument: {other}\n{}", USAGE)),
        }
    }
    Ok(Some(a))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("tadterm: {}", e);
        std::process::exit(1);
    }
}

/// Base font metrics exactly like the app/canvas use them.
fn base_metrics(font: &Font) -> (u32, u32, f32) {
    let base_px = font.size.round().clamp(6.0, 96.0);
    let bf = font.scaled(base_px);
    (bf.cell_w.max(1), bf.cell_h.max(1), base_px)
}

fn apply_override(
    base: Camera,
    world: &World,
    ov: &Override,
    w: u32,
    h: u32,
    cw: u32,
    ch: u32,
) -> Camera {
    let mut cam = if ov.fit { fit_all(&world.panes, w, h, cw, ch) } else { base };
    if let Some((x, y)) = ov.camera {
        cam.x = x;
        cam.y = y;
    }
    if let Some(z) = ov.zoom {
        cam = zoom_center(cam, w, h, cw, ch, z);
    }
    cam
}

fn fallback_world(frame: &Frame, session: &str) -> World {
    World {
        session: session.to_string(),
        panes: vec![PaneInfo {
            id: frame.pane,
            x: 0,
            y: 0,
            cols: frame.cols.max(20),
            rows: frame.rows.max(5),
            title: frame.title.clone(),
            shell: String::new(),
            cwd: None,
            argv: None,
            alive: true,
            exit_code: None,
            attention: false,
            cpu_pct: 0.0,
        }],
        camera: Camera::default(),
        focus: Some(frame.pane),
        bookmarks: vec![],
        broadcast: vec![],
    }
}

fn write_canvas_shot(
    out: &std::path::Path,
    theme: &Theme,
    font: Font,
    world: &World,
    frames: &HashMap<u32, Frame>,
    stats: Option<&Stats>,
    camera: Camera,
    extra: &str,
) -> Result<(), String> {
    let (cw, ch, base_px) = base_metrics(&font);
    let _ = base_px;
    let mut cache = CanvasCache::new(font);
    let clock = local_hhmm();
    let st = CanvasState {
        world,
        frames,
        stats,
        camera,
        theme,
        help: false,
        prefix_pending: false,
        frame_ms: 0.0,
        clock,
        preview: None,
        scroll: None,
        search: None,
        blocks: None,
        card: None,
        ai: None,
        status: None,
        live_sel: None,
        hover_link: None,
        ime_preedit: None,
        ime_enabled: false,
    };
    let (w, h, px) = render_canvas(&mut cache, &st, SHOT_W, SHOT_H);
    write_ppm(out, w, h, &px).map_err(|e| format!("cannot write {}: {}", out.display(), e))?;
    let nonblack = px.iter().filter(|&&p| p != 0).count();
    println!(
        "tadterm: wrote {} ({}x{}, theme {}, zoom {:.0}%, panes {}, {} non-zero px{})",
        out.display(),
        w,
        h,
        theme.name,
        camera.zoom * 100.0,
        world.panes.len(),
        nonblack,
        extra
    );
    let _ = (cw, ch);
    Ok(())
}

fn run() -> Result<(), String> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };
    let theme = Theme::by_name(&args.theme);
    let font = Font::load(args.font.as_deref(), args.size)?;

    if let Some(out) = &args.demo_shot {
        let mut world = demo_world();
        // Readable default view at 1200x800: the canvas viewport starts below the
        // 28px HUD and reserves the title row, so camera y=0 shows pane titles.
        world.camera = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let frames = demo_frames();
        let stats = demo_stats();
        let (cw, ch, _) = base_metrics(&font);
        let cam = apply_override(world.camera, &world, &args.ov, SHOT_W, SHOT_H, cw, ch);
        write_canvas_shot(out, &theme, font, &world, &frames, Some(&stats), cam, "")?;
        return Ok(());
    }

    if let Some(out) = &args.shot {
        let socket = args.socket.clone().unwrap_or_else(default_socket_path);
        let (handle, rx, attach) = connect_and_attach(&socket, &args.session, 120, 40)
            .map_err(|e| format!("cannot attach to {}: {}", socket.display(), e))?;
        let (world, frames, stats) = collect_shot(&rx, attach, &args.session);
        let (cw, ch, _) = base_metrics(&font);
        let cam = apply_override(world.camera, &world, &args.ov, SHOT_W, SHOT_H, cw, ch);
        let res = write_canvas_shot(out, &theme, font, &world, &frames, stats.as_ref(), cam, "");
        let _ = handle.detach();
        res?;
        return Ok(());
    }

    let (cw, ch, _) = base_metrics(&font);

    if args.demo {
        let mut world = demo_world();
        world.camera = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let frames = demo_frames();
        let stats = demo_stats();
        let title = format!("tadterm — S1 demo ({})", theme.name);
        return run_window(StartState {
            title,
            font,
            theme,
            world,
            frames,
            stats: Some(stats),
            client: None,
            rx: None,
        });
    }

    let socket = args.socket.clone().unwrap_or_else(default_socket_path);
    let (handle, rx, attach) = connect_and_attach(&socket, &args.session, 120, 40)
        .map_err(|e| format!("cannot attach to {} (session {}): {}", socket.display(), args.session, e))?;
    let had_world = attach.world.is_some();
    let mut world = attach.world.clone().unwrap_or_else(|| fallback_world(&attach.frame, &args.session));
    let mut frames = HashMap::new();
    frames.insert(attach.frame.pane, attach.frame.clone());
    let stats: Option<Stats> = None;
    let _ = (had_world, &mut world, &mut frames);
    let title = format!("tadterm — S1 — {}", args.session);
    let _ = (cw, ch);
    run_window(StartState {
        title,
        font,
        theme,
        world,
        frames,
        stats,
        client: Some(handle),
        rx: Some(rx),
    })
}

/// `--shot`: wait (up to ~2 s) for layout + first frame of every pane.
fn collect_shot(
    rx: &std::sync::mpsc::Receiver<ClientMsg>,
    attach: tadd_proto::AttachResult,
    session: &str,
) -> (World, HashMap<u32, Frame>, Option<Stats>) {
    let had_world = attach.world.is_some();
    let mut saw_layout = had_world;
    let mut world = attach.world.unwrap_or_else(|| fallback_world(&attach.frame, session));
    let mut frames: HashMap<u32, Frame> = HashMap::new();
    frames.insert(attach.frame.pane, attach.frame.clone());
    let mut stats: Option<Stats> = None;
    let deadline = Instant::now() + Duration::from_millis(2000);
    loop {
        let all = !world.panes.is_empty() && world.panes.iter().all(|p| frames.contains_key(&p.id));
        if all && saw_layout {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(ClientMsg::Frame(f)) => {
                frames.insert(f.pane, f);
            }
            Ok(ClientMsg::Layout(w)) => {
                world = w;
                saw_layout = true;
                let ids: Vec<u32> = world.panes.iter().map(|p| p.id).collect();
                frames.retain(|id, _| ids.contains(id));
            }
            Ok(ClientMsg::Stats(s)) => stats = Some(s),
            Ok(ClientMsg::Exit(x)) => {
                if let Some(p) = world.panes.iter_mut().find(|p| p.id == x.pane) {
                    p.alive = false;
                    p.exit_code = Some(x.code);
                    p.attention = true;
                }
            }
            Ok(ClientMsg::Bell(b)) => {
                if let Some(p) = world.panes.iter_mut().find(|p| p.id == b.pane) {
                    p.attention = true;
                }
            }
            Ok(ClientMsg::Disconnected(_)) => break,
            Err(_) => break,
        }
    }
    (world, frames, stats)
}
