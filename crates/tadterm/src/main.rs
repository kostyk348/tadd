//! `tadterm` CLI: windowed client, `--demo`, `--demo-shot`, `--shot`.

use std::path::PathBuf;

use tadterm::app::run_window;
use tadterm::client::{connect_and_attach, default_socket_path};
use tadterm::demo::demo_frame;
use tadterm::font::Font;
use tadterm::ppm::write_ppm;
use tadterm::render::{render_frame, Theme};

const USAGE: &str = "\
usage: tadterm [--socket PATH] [--session main] [--font PATH] [--size PT]
               [--theme calm|rig] [--demo] [--demo-shot FILE.ppm] [--shot FILE.ppm]

  --socket PATH       daemon Unix socket (default: $TADD_SOCK | $XDG_RUNTIME_DIR/tadd/tadd.sock | /tmp/tadd-$UID/tadd.sock)
  --session NAME      session to attach to (default: main)
  --font PATH         TTF font file (default: $TADTERM_FONT, IBM Plex Mono, DejaVu Sans Mono, fc-match monospace)
  --size PT           font size in px (default: 16)
  --theme calm|rig    color theme (default: calm)
  --demo              synthetic frame, no daemon
  --demo-shot FILE    render the demo frame to a PPM file and exit (no window)
  --shot FILE         attach, render the first frame to a PPM file and exit (no window)
";

struct Args {
    socket: Option<PathBuf>,
    session: String,
    font: Option<String>,
    size: f32,
    theme: String,
    demo: bool,
    demo_shot: Option<PathBuf>,
    shot: Option<PathBuf>,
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

fn run() -> Result<(), String> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };
    let theme = Theme::by_name(&args.theme);
    let font = Font::load(args.font.as_deref(), args.size)?;

    if let Some(out) = &args.demo_shot {
        let frame = demo_frame(theme.name);
        let (w, h, px) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        write_ppm(out, w, h, &px).map_err(|e| format!("cannot write {}: {}", out.display(), e))?;
        println!("tadterm: wrote {} ({}x{}, theme {})", out.display(), w, h, theme.name);
        return Ok(());
    }

    if let Some(out) = &args.shot {
        let socket = args.socket.clone().unwrap_or_else(default_socket_path);
        let (handle, _rx, frame) = connect_and_attach(&socket, &args.session, 80, 24)
            .map_err(|e| format!("cannot attach to {}: {}", socket.display(), e))?;
        let (w, h, px) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        let res = write_ppm(out, w, h, &px).map_err(|e| format!("cannot write {}: {}", out.display(), e));
        let _ = handle.detach();
        res?;
        println!(
            "tadterm: wrote {} ({}x{}, session {}, seq {})",
            out.display(),
            w,
            h,
            frame.session,
            frame.seq
        );
        return Ok(());
    }

    if args.demo {
        let frame = demo_frame(theme.name);
        let title = format!("tadterm — demo ({})", theme.name);
        return run_window(title, font, theme, frame, None, None);
    }

    let socket = args.socket.clone().unwrap_or_else(default_socket_path);
    let cols = (960 / font.cell_w).clamp(20, 400) as u16;
    let rows = (600 / font.cell_h).clamp(5, 200) as u16;
    let (handle, rx, frame) = connect_and_attach(&socket, &args.session, cols, rows)
        .map_err(|e| format!("cannot attach to {} (session {}): {}", socket.display(), args.session, e))?;
    let title = format!("tadterm — {}", args.session);
    run_window(title, font, theme, frame, Some(handle), Some(rx))
}
