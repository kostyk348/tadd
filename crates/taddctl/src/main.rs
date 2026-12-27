//! taddctl — CLI client for the tadd daemon (S1: worlds of panes).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tadd_proto::*;

fn default_sock_path() -> PathBuf {
    if let Ok(p) = std::env::var("TADD_SOCK") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("tadd").join("tadd.sock");
        }
    }
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/tadd-{uid}")).join("tadd.sock")
}

fn die(msg: impl AsRef<str>) -> ! {
    eprintln!("taddctl: {}", msg.as_ref());
    std::process::exit(1);
}

struct Cli {
    sock: Option<PathBuf>,
    session: String,
    json: bool,
    args: Vec<String>,
}

fn parse_cli() -> Cli {
    let mut c = Cli {
        sock: None,
        session: "main".to_string(),
        json: false,
        args: Vec::new(),
    };
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    // Global flags may appear before the command.
    while i < raw.len() {
        match raw[i].as_str() {
            "--sock" => {
                i += 1;
                if i >= raw.len() {
                    die("--sock requires a value");
                }
                c.sock = Some(PathBuf::from(&raw[i]));
                i += 1;
            }
            "--session" | "-s" => {
                i += 1;
                if i >= raw.len() {
                    die("--session requires a value");
                }
                c.session = raw[i].clone();
                i += 1;
            }
            "--json" => {
                c.json = true;
                i += 1;
            }
            _ => break,
        }
    }
    c.args = raw[i..].to_vec();
    c
}

/// Global flags are also accepted after the command.
fn global_flag(cli: &mut Cli, args: &[String], i: &mut usize) -> bool {
    match args[*i].as_str() {
        "--json" => {
            cli.json = true;
            true
        }
        "--sock" => {
            *i += 1;
            if *i >= args.len() {
                die("--sock requires a value");
            }
            cli.sock = Some(PathBuf::from(&args[*i]));
            true
        }
        "--session" | "-s" => {
            *i += 1;
            if *i >= args.len() {
                die("--session requires a value");
            }
            cli.session = args[*i].clone();
            true
        }
        _ => false,
    }
}

fn take_val(args: &[String], i: &mut usize, name: &str) -> String {
    *i += 1;
    if *i >= args.len() {
        die(format!("{name} requires a value"));
    }
    args[*i].clone()
}

fn parse_num<T: std::str::FromStr>(s: &str, name: &str) -> T {
    s.parse().unwrap_or_else(|_| die(format!("bad value for {name}: {s}")))
}

fn send_request(sock: &PathBuf, req: &Req) -> Resp {
    let mut stream = UnixStream::connect(sock)
        .unwrap_or_else(|e| die(format!("connect {}: {e}", sock.display())));
    let mut line = serde_json::to_string(req).unwrap_or_else(|e| die(format!("encode: {e}")));
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .unwrap_or_else(|e| die(format!("write: {e}")));
    stream.flush().ok();
    let reader = BufReader::new(stream);
    for l in reader.lines() {
        let l = match l {
            Ok(l) => l,
            Err(e) => die(format!("read: {e}")),
        };
        let t = l.trim();
        if t.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(t) {
            Ok(v) => v,
            Err(_) => continue,
        };
        // Skip push events.
        if v.get("event").is_some() {
            continue;
        }
        if v.get("id").and_then(|x| x.as_u64()) == Some(req.id) {
            match serde_json::from_value::<Resp>(v) {
                Ok(r) => return r,
                Err(e) => die(format!("bad response: {e}")),
            }
        }
    }
    die("connection closed before response")
}

fn ok_or_die(resp: Resp) -> Value {
    if resp.ok {
        resp.data.unwrap_or(Value::Null)
    } else {
        die(resp.error.unwrap_or_else(|| "unknown error".to_string()))
    }
}

/// One-shot RPC: returns `data` or dies on `ok:false`.
fn rpc(sock: &PathBuf, method: &str, params: Value) -> Value {
    let req = Req {
        id: 1,
        method: method.to_string(),
        params,
    };
    ok_or_die(send_request(sock, &req))
}

/// Split `--argv` text into arguments, honouring simple shell quoting.
/// Convenience: for `<shell> -c <words...>` the command words are joined into
/// one argument, so `--argv '/bin/sh -c exit 7'` runs `sh -c 'exit 7'`.
fn parse_argv(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if q == '"' && c == '\\' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    has = true;
                }
                '\\' => {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                        has = true;
                    }
                }
                c if c.is_whitespace() => {
                    if has || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        has = false;
                    }
                }
                c => {
                    cur.push(c);
                    has = true;
                }
            },
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    if out.len() > 3 && out[1] == "-c" {
        let base = out[0].rsplit('/').next().unwrap_or("");
        if matches!(base, "sh" | "bash" | "dash" | "zsh" | "fish") {
            let cmd = out[2..].join(" ");
            out.truncate(2);
            out.push(cmd);
        }
    }
    out
}

/// Collapse control characters to spaces and truncate to `max` chars.
fn one_line(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if flat.chars().count() > max {
        let mut t: String = flat.chars().take(max).collect();
        t.push_str("...");
        t
    } else {
        flat
    }
}

fn print_world_text(w: &World) {
    for p in &w.panes {
        let state = if p.alive {
            "alive".to_string()
        } else {
            format!("exit({})", p.exit_code.unwrap_or(-1))
        };
        println!(
            "pane {}\tx={}\ty={}\t{}x{}\t{}\tattention={}\tcpu={:.1}%\t{}",
            p.id,
            p.x,
            p.y,
            p.cols,
            p.rows,
            state,
            if p.attention { 1 } else { 0 },
            p.cpu_pct,
            p.title
        );
    }
    println!(
        "camera\tx={}\ty={}\tzoom={}\tfocus={}",
        w.camera.x,
        w.camera.y,
        w.camera.zoom,
        w.focus
            .map(|f| f.to_string())
            .unwrap_or_else(|| "-".to_string())
    );
    for b in &w.bookmarks {
        println!("bookmark\t{}\tx={}\ty={}\tzoom={}", b.name, b.x, b.y, b.zoom);
    }
    if !w.broadcast.is_empty() {
        let ids: Vec<String> = w.broadcast.iter().map(|id| id.to_string()).collect();
        println!("broadcast\t{}", ids.join(","));
    }
}

fn print_world_json_or_text(data: &Value, json_out: bool) {
    if json_out {
        println!("{data}");
    } else if let Ok(w) = serde_json::from_value::<World>(data.clone()) {
        print_world_text(&w);
    } else {
        println!("{data}");
    }
}

fn main() {
    let mut cli = parse_cli();
    let args = cli.args.clone();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!(
            "usage: taddctl [--sock PATH] [--session main] [--json] <command> [flags]\n\
             commands:\n\
             \x20 list | new [--name N] [--shell S] [--cwd D] [--cols N] [--rows N] | ping | kill | detach\n\
             \x20 snapshot [--pane N] [--scrollback]\n\
             \x20 links [--pane N] [--json]\n\
             \x20 send [--pane N] <text> | send-line [--pane N] <text>\n\
             \x20 wait [--pane N] [--contains STR] [--idle MS] [--timeout MS] [--scrollback]\n\
             \x20 resize [--pane N] --cols N --rows N | signal [--pane N] <int|term|kill|hup>\n\
             \x20 world [--json] | panes\n\
             \x20 pane-new [--x X --y Y] [--cols C --rows R] [--near N --dir right|down]\n\
             \x20          [--shell S] [--cwd D] [--argv 'a b c'] [--no-focus]\n\
             \x20 split [--dir right|down] [--near N]\n\
             \x20 pane-move --pane N --x X --y Y\n\
             \x20 pane-resize --pane N --cols C --rows R [--x X] [--y Y]\n\
             \x20 pane-close --pane N | focus --pane N\n\
             \x20 camera --x X --y Y --zoom Z\n\
             \x20 bookmark add <name> [--x X --y Y --zoom Z] | bookmark remove <name>\n\
             \x20 broadcast set --panes 1,3 | broadcast clear\n\
             \x20 search QUERY [--pane N] [--limit N]\n\
             \x20 up FILE.toml [--session N]\n\
             \x20 undelete [--pane N]\n\
             \x20 blocks [--pane N] [--limit N] [--json]\n\
             \x20 block <id> [--json]\n\
             \x20 stats [--timeout MS]"
        );
        std::process::exit(if args.is_empty() { 1 } else { 0 });
    }
    let cmd = args[0].as_str();

    match cmd {
        "ping" => {
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(&sock, "ping", json!({}));
            if cli.json {
                println!("{data}");
            } else {
                println!("pong");
            }
        }
        "list" => {
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(&sock, "session.list", json!({}));
            if cli.json {
                println!("{data}");
            } else if let Some(list) = data.get("sessions").and_then(|v| v.as_array()) {
                for s in list {
                    if let Ok(info) = serde_json::from_value::<SessionInfo>(s.clone()) {
                        println!(
                            "{}\t{}x{}\t{}\tpid={}\t{}\t{}\tpanes={}",
                            info.name,
                            info.cols,
                            info.rows,
                            if info.alive { "alive" } else { "dead" },
                            info.pid,
                            info.shell,
                            info.title,
                            info.panes
                        );
                    }
                }
            }
        }
        "new" => {
            let mut name: Option<String> = None;
            let mut shell: Option<String> = None;
            let mut cwd: Option<String> = None;
            let mut cols: Option<u16> = None;
            let mut rows: Option<u16> = None;
            let mut argv: Option<Vec<String>> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--name" => name = Some(take_val(&args, &mut i, "--name")),
                    "--shell" => shell = Some(take_val(&args, &mut i, "--shell")),
                    "--cwd" => cwd = Some(take_val(&args, &mut i, "--cwd")),
                    "--argv" => {
                        let v = take_val(&args, &mut i, "--argv");
                        argv = Some(parse_argv(&v));
                    }
                    "--cols" => {
                        let v = take_val(&args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(&args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    other => die(format!("unknown flag for new: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = NewSessionParams {
                name,
                shell,
                cwd,
                cols,
                rows,
                argv,
                env: Vec::new(),
            };
            let data = rpc(&sock, "session.new", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                println!(
                    "{}",
                    data.get("session").and_then(|v| v.as_str()).unwrap_or("")
                );
            }
        }
        "snapshot" => {
            let mut scrollback = false;
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--scrollback" => scrollback = true,
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other => die(format!("unknown flag for snapshot: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = SnapshotParams {
                session: cli.session.clone(),
                pane,
                scrollback,
            };
            let data = rpc(&sock, "snapshot", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else if scrollback {
                let text = data
                    .get("scrollback_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                println!("{text}");
            } else {
                match serde_json::from_value::<Snapshot>(data) {
                    Ok(snap) => println!("{}", snap.frame.text()),
                    Err(e) => die(format!("bad snapshot: {e}")),
                }
            }
        }
        "links" => {
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other => die(format!("unknown flags for links: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = SnapshotParams {
                session: cli.session.clone(),
                pane,
                scrollback: false,
            };
            let data = rpc(&sock, "snapshot", serde_json::to_value(params).unwrap());
            let links = data
                .get("frame")
                .and_then(|f| f.get("links"))
                .and_then(|l| l.as_array())
                .cloned()
                .unwrap_or_default();
            if cli.json {
                println!("{}", json!({"pane": pane, "links": links}));
            } else {
                let spans: Vec<LinkSpan> = links
                    .iter()
                    .map(|v| {
                        serde_json::from_value::<LinkSpan>(v.clone())
                            .unwrap_or_else(|e| die(format!("bad link span: {e}")))
                    })
                    .collect();
                for l in &spans {
                    println!("{}\t{}\t{}\t{}", l.row, l.col, l.len, l.uri);
                }
            }
        }
        "send" | "send-line" => {
            let mut pane: u32 = 0;
            let mut text: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for {cmd}: {other}"))
                    }
                    other => {
                        if text.is_none() {
                            text = Some(other.to_string());
                        } else {
                            die(format!("unexpected argument for {cmd}: {other}"));
                        }
                    }
                }
                i += 1;
            }
            let text = text.unwrap_or_else(|| die(format!("{cmd} requires text")));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let mut data = text.into_bytes();
            if cmd == "send-line" {
                data.push(b'\r');
            }
            let params = InputParams {
                session: cli.session.clone(),
                pane,
                data,
            };
            let data = rpc(&sock, "input", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            }
        }
        "wait" => {
            let mut contains: Option<String> = None;
            let mut idle: Option<u64> = None;
            let mut timeout: u64 = 5000;
            let mut scrollback = false;
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--contains" => contains = Some(take_val(&args, &mut i, "--contains")),
                    "--idle" => {
                        let v = take_val(&args, &mut i, "--idle");
                        idle = Some(parse_num(&v, "--idle"));
                    }
                    "--timeout" => {
                        let v = take_val(&args, &mut i, "--timeout");
                        timeout = parse_num(&v, "--timeout");
                    }
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    "--scrollback" => scrollback = true,
                    other => die(format!("unknown flag for wait: {other}")),
                }
                i += 1;
            }
            if contains.is_none() && idle.is_none() {
                die("wait requires --contains or --idle");
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let mut params = serde_json::to_value(WaitParams {
                session: cli.session.clone(),
                pane,
                contains,
                idle_ms: idle,
                timeout_ms: timeout,
            })
            .unwrap_or(Value::Null);
            if scrollback {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("scrollback".into(), Value::Bool(true));
                }
            }
            let data = rpc(&sock, "wait", params);
            if cli.json {
                println!("{data}");
            }
            match serde_json::from_value::<WaitResult>(data) {
                Ok(wr) => {
                    if !cli.json {
                        println!("{}", wr.frame.text());
                    }
                    if !wr.matched {
                        std::process::exit(2);
                    }
                }
                Err(e) => die(format!("bad wait result: {e}")),
            }
        }
        "resize" => {
            let mut cols: Option<u16> = None;
            let mut rows: Option<u16> = None;
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--cols" => {
                        let v = take_val(&args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(&args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other => die(format!("unknown flag for resize: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = ResizeParams {
                session: cli.session.clone(),
                pane,
                cols: cols.unwrap_or_else(|| die("resize requires --cols")),
                rows: rows.unwrap_or_else(|| die("resize requires --rows")),
            };
            let data = rpc(&sock, "resize", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            }
        }
        "signal" => {
            let mut pane: u32 = 0;
            let mut sig: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for signal: {other}"))
                    }
                    other => sig = Some(other.to_string()),
                }
                i += 1;
            }
            let sig = sig.unwrap_or_else(|| die("signal requires a name (int|term|kill|hup)"));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = SignalParams {
                session: cli.session.clone(),
                pane,
                signal: sig,
            };
            let data = rpc(&sock, "signal", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            }
        }
        "kill" => {
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(
                &sock,
                "session.kill",
                serde_json::to_value(SessionRef {
                    session: cli.session.clone(),
                })
                .unwrap(),
            );
            if cli.json {
                println!("{data}");
            }
        }
        "detach" => {
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(
                &sock,
                "detach",
                serde_json::to_value(SessionRef {
                    session: cli.session.clone(),
                })
                .unwrap(),
            );
            if cli.json {
                println!("{data}");
            }
        }

        // ------------------------------------------------ S1 world commands

        "world" => {
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                die(format!("unknown flag for world: {}", args[i]));
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(
                &sock,
                "world.get",
                json!({ "session": cli.session.clone() }),
            );
            print_world_json_or_text(&data, cli.json);
        }
        "panes" => {
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                die(format!("unknown flag for panes: {}", args[i]));
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let data = rpc(
                &sock,
                "world.get",
                json!({ "session": cli.session.clone() }),
            );
            if cli.json {
                println!("{data}");
            } else if let Ok(w) = serde_json::from_value::<World>(data) {
                for p in &w.panes {
                    println!(
                        "{}\t{},{}  {}x{}\t{}\t{}",
                        p.id,
                        p.x,
                        p.y,
                        p.cols,
                        p.rows,
                        if p.alive { "alive" } else { "dead" },
                        p.title
                    );
                }
            }
        }
        "pane-new" => {
            let mut x: Option<i32> = None;
            let mut y: Option<i32> = None;
            let mut cols: Option<u16> = None;
            let mut rows: Option<u16> = None;
            let mut near: Option<u32> = None;
            let mut dir: Option<String> = None;
            let mut shell: Option<String> = None;
            let mut cwd: Option<String> = None;
            let mut argv: Option<Vec<String>> = None;
            let mut no_focus = false;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--x" => {
                        let v = take_val(&args, &mut i, "--x");
                        x = Some(parse_num(&v, "--x"));
                    }
                    "--y" => {
                        let v = take_val(&args, &mut i, "--y");
                        y = Some(parse_num(&v, "--y"));
                    }
                    "--cols" => {
                        let v = take_val(&args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(&args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--near" => {
                        let v = take_val(&args, &mut i, "--near");
                        near = Some(parse_num(&v, "--near"));
                    }
                    "--dir" => dir = Some(take_val(&args, &mut i, "--dir")),
                    "--shell" => shell = Some(take_val(&args, &mut i, "--shell")),
                    "--cwd" => cwd = Some(take_val(&args, &mut i, "--cwd")),
                    "--argv" => {
                        let v = take_val(&args, &mut i, "--argv");
                        argv = Some(parse_argv(&v));
                    }
                    "--no-focus" => no_focus = true,
                    other => die(format!("unknown flag for pane-new: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = PaneNewParams {
                session: cli.session.clone(),
                x,
                y,
                cols,
                rows,
                shell,
                cwd,
                argv,
                env: Vec::new(),
                near,
                dir,
                focus: if no_focus { Some(false) } else { None },
            };
            let data = rpc(&sock, "pane.new", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                println!("{}", data.get("pane").and_then(|v| v.as_u64()).unwrap_or(0));
            }
        }
        "split" => {
            let mut near: u32 = 0;
            let mut dir = "right".to_string();
            let mut cols: Option<u16> = None;
            let mut rows: Option<u16> = None;
            let mut shell: Option<String> = None;
            let mut cwd: Option<String> = None;
            let mut argv: Option<Vec<String>> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--near" => {
                        let v = take_val(&args, &mut i, "--near");
                        near = parse_num(&v, "--near");
                    }
                    "--dir" => dir = take_val(&args, &mut i, "--dir"),
                    "--cols" => {
                        let v = take_val(&args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(&args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--shell" => shell = Some(take_val(&args, &mut i, "--shell")),
                    "--cwd" => cwd = Some(take_val(&args, &mut i, "--cwd")),
                    "--argv" => {
                        let v = take_val(&args, &mut i, "--argv");
                        argv = Some(parse_argv(&v));
                    }
                    other => die(format!("unknown flag for split: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = SplitParams {
                session: cli.session.clone(),
                near,
                dir,
                cols,
                rows,
                shell,
                cwd,
                argv,
            };
            let data = rpc(&sock, "split", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                println!("{}", data.get("pane").and_then(|v| v.as_u64()).unwrap_or(0));
            }
        }
        "pane-move" => {
            let mut pane: u32 = 0;
            let mut x: Option<i32> = None;
            let mut y: Option<i32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    "--x" => {
                        let v = take_val(&args, &mut i, "--x");
                        x = Some(parse_num(&v, "--x"));
                    }
                    "--y" => {
                        let v = take_val(&args, &mut i, "--y");
                        y = Some(parse_num(&v, "--y"));
                    }
                    other => die(format!("unknown flag for pane-move: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = PaneMoveParams {
                session: cli.session.clone(),
                pane,
                x: x.unwrap_or_else(|| die("pane-move requires --x")),
                y: y.unwrap_or_else(|| die("pane-move requires --y")),
            };
            let data = rpc(&sock, "pane.move", serde_json::to_value(params).unwrap());
            print_world_json_or_text(&data, cli.json);
        }
        "pane-resize" => {
            let mut pane: u32 = 0;
            let mut cols: Option<u16> = None;
            let mut rows: Option<u16> = None;
            let mut x: Option<i32> = None;
            let mut y: Option<i32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    "--cols" => {
                        let v = take_val(&args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(&args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--x" => {
                        let v = take_val(&args, &mut i, "--x");
                        x = Some(parse_num(&v, "--x"));
                    }
                    "--y" => {
                        let v = take_val(&args, &mut i, "--y");
                        y = Some(parse_num(&v, "--y"));
                    }
                    other => die(format!("unknown flag for pane-resize: {other}")),
                }
                i += 1;
            }
            let cols = cols.unwrap_or_else(|| die("pane-resize requires --cols"));
            let rows = rows.unwrap_or_else(|| die("pane-resize requires --rows"));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let session = cli.session.clone();
            // Missing x/y: keep the pane's current position from the world.
            let (mut px, mut py) = (x, y);
            if px.is_none() || py.is_none() {
                let w = rpc(&sock, "world.get", json!({ "session": session.clone() }));
                let panes = w
                    .get("panes")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let cur = panes
                    .iter()
                    .filter_map(|p| serde_json::from_value::<PaneInfo>(p.clone()).ok())
                    .find(|p| p.id == pane)
                    .unwrap_or_else(|| die(format!("no such pane: {pane}")));
                if px.is_none() {
                    px = Some(cur.x);
                }
                if py.is_none() {
                    py = Some(cur.y);
                }
            }
            let params = PaneGeometryParams {
                session,
                pane,
                x: px.unwrap(),
                y: py.unwrap(),
                cols,
                rows,
            };
            let data = rpc(
                &sock,
                "pane.set_geometry",
                serde_json::to_value(params).unwrap(),
            );
            print_world_json_or_text(&data, cli.json);
        }
        "pane-close" => {
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other => die(format!("unknown flag for pane-close: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = PaneRef {
                session: cli.session.clone(),
                pane,
            };
            let data = rpc(&sock, "pane.close", serde_json::to_value(params).unwrap());
            print_world_json_or_text(&data, cli.json);
        }
        "focus" => {
            let mut pane: u32 = 0;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = parse_num(&v, "--pane");
                    }
                    other => die(format!("unknown flag for focus: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = PaneRef {
                session: cli.session.clone(),
                pane,
            };
            let data = rpc(&sock, "pane.focus", serde_json::to_value(params).unwrap());
            print_world_json_or_text(&data, cli.json);
        }
        "camera" => {
            let mut cx: Option<f32> = None;
            let mut cy: Option<f32> = None;
            let mut zoom: Option<f32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--x" => {
                        let v = take_val(&args, &mut i, "--x");
                        cx = Some(parse_num(&v, "--x"));
                    }
                    "--y" => {
                        let v = take_val(&args, &mut i, "--y");
                        cy = Some(parse_num(&v, "--y"));
                    }
                    "--zoom" => {
                        let v = take_val(&args, &mut i, "--zoom");
                        zoom = Some(parse_num(&v, "--zoom"));
                    }
                    other => die(format!("unknown flag for camera: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = CameraSetParams {
                session: cli.session.clone(),
                x: cx.unwrap_or_else(|| die("camera requires --x")),
                y: cy.unwrap_or_else(|| die("camera requires --y")),
                zoom: zoom.unwrap_or_else(|| die("camera requires --zoom")),
            };
            let data = rpc(&sock, "camera.set", serde_json::to_value(params).unwrap());
            print_world_json_or_text(&data, cli.json);
        }
        "bookmark" => {
            if args.len() < 2 {
                die("bookmark requires 'add <name>' or 'remove <name>'");
            }
            let sub = args[1].as_str();
            let mut name: Option<String> = None;
            let mut bx: Option<f32> = None;
            let mut by: Option<f32> = None;
            let mut bz: Option<f32> = None;
            let mut i = 2;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--x" => {
                        let v = take_val(&args, &mut i, "--x");
                        bx = Some(parse_num(&v, "--x"));
                    }
                    "--y" => {
                        let v = take_val(&args, &mut i, "--y");
                        by = Some(parse_num(&v, "--y"));
                    }
                    "--zoom" => {
                        let v = take_val(&args, &mut i, "--zoom");
                        bz = Some(parse_num(&v, "--zoom"));
                    }
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for bookmark: {other}"))
                    }
                    other => {
                        if name.is_none() {
                            name = Some(other.to_string());
                        } else {
                            die(format!("unexpected argument for bookmark: {other}"));
                        }
                    }
                }
                i += 1;
            }
            let name = name.unwrap_or_else(|| die("bookmark requires a name"));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            match sub {
                "add" => {
                    if bx.is_none() || by.is_none() || bz.is_none() {
                        let w = rpc(
                            &sock,
                            "world.get",
                            json!({ "session": cli.session.clone() }),
                        );
                        let cam = w
                            .get("camera")
                            .cloned()
                            .and_then(|c| serde_json::from_value::<Camera>(c).ok())
                            .unwrap_or_default();
                        if bx.is_none() {
                            bx = Some(cam.x);
                        }
                        if by.is_none() {
                            by = Some(cam.y);
                        }
                        if bz.is_none() {
                            bz = Some(cam.zoom);
                        }
                    }
                    let params = BookmarkAddParams {
                        session: cli.session.clone(),
                        name,
                        x: bx.unwrap(),
                        y: by.unwrap(),
                        zoom: bz.unwrap(),
                    };
                    let data = rpc(&sock, "bookmark.add", serde_json::to_value(params).unwrap());
                    print_world_json_or_text(&data, cli.json);
                }
                "remove" => {
                    let params = BookmarkRemoveParams {
                        session: cli.session.clone(),
                        name,
                    };
                    let data =
                        rpc(&sock, "bookmark.remove", serde_json::to_value(params).unwrap());
                    print_world_json_or_text(&data, cli.json);
                }
                other => die(format!("unknown bookmark subcommand: {other}")),
            }
        }
        // ------------------------------------------------ S2 commands

        "broadcast" => {
            if args.len() < 2 {
                die("broadcast requires 'set --panes LIST' or 'clear'");
            }
            let sub = args[1].as_str();
            if sub != "set" && sub != "clear" {
                die(format!("unknown broadcast subcommand: {sub}"));
            }
            let mut panes: Vec<u32> = Vec::new();
            let mut saw_panes = false;
            let mut i = 2;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--panes" => {
                        let v = take_val(&args, &mut i, "--panes");
                        panes.clear();
                        for part in v.split(',') {
                            let part = part.trim();
                            if part.is_empty() {
                                continue;
                            }
                            panes.push(parse_num(part, "--panes"));
                        }
                        saw_panes = true;
                    }
                    other => die(format!("unknown flag for broadcast: {other}")),
                }
                i += 1;
            }
            if sub == "clear" {
                panes.clear();
            } else if !saw_panes {
                die("broadcast set requires --panes LIST");
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = BroadcastSetParams {
                session: cli.session.clone(),
                panes,
            };
            let data = rpc(&sock, "broadcast.set", serde_json::to_value(params).unwrap());
            print_world_json_or_text(&data, cli.json);
        }
        "search" => {
            let mut query: Option<String> = None;
            let mut pane: Option<u32> = None;
            let mut limit: Option<u32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = Some(parse_num(&v, "--pane"));
                    }
                    "--limit" => {
                        let v = take_val(&args, &mut i, "--limit");
                        limit = Some(parse_num(&v, "--limit"));
                    }
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for search: {other}"))
                    }
                    other => {
                        if query.is_none() {
                            query = Some(other.to_string());
                        } else {
                            die(format!("unexpected argument for search: {other}"));
                        }
                    }
                }
                i += 1;
            }
            let query = query.unwrap_or_else(|| die("search requires QUERY"));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = SearchParams {
                session: cli.session.clone(),
                pane,
                query,
                limit,
            };
            let data = rpc(&sock, "search", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                let res: SearchResult = serde_json::from_value(data)
                    .unwrap_or_else(|e| die(format!("bad search result: {e}")));
                for m in &res.matches {
                    println!(
                        "pane {} line {} {} {}",
                        m.pane,
                        m.line,
                        if m.scrollback { "scrollback" } else { "screen" },
                        m.text
                    );
                }
                println!("matches: {} (total {})", res.matches.len(), res.total);
            }
        }
        "up" => {
            let mut file: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for up: {other}"))
                    }
                    other => {
                        if file.is_none() {
                            file = Some(other.to_string());
                        } else {
                            die(format!("unexpected argument for up: {other}"));
                        }
                    }
                }
                i += 1;
            }
            let file = file.unwrap_or_else(|| die("up requires FILE.toml"));
            let raw = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| die(format!("cannot read {file}: {e}")));
            let recipe: Recipe = toml::from_str(&raw)
                .unwrap_or_else(|e| die(format!("bad recipe {file}: {e}")));
            if recipe.panes.is_empty() {
                die(format!("recipe {file} has no [[panes]]"));
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = RecipeApplyParams {
                session: Some(cli.session.clone()),
                recipe,
            };
            let data = rpc(
                &sock,
                "recipe.apply",
                serde_json::to_value(params).unwrap(),
            );
            print_world_json_or_text(&data, cli.json);
        }
        "undelete" => {
            let mut pane: Option<u32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = Some(parse_num(&v, "--pane"));
                    }
                    other => die(format!("unknown flag for undelete: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = PaneUndeleteParams {
                session: cli.session.clone(),
                pane,
            };
            let data = rpc(
                &sock,
                "pane.undelete",
                serde_json::to_value(params).unwrap(),
            );
            if cli.json {
                println!("{data}");
            } else {
                let res: PaneNewResult = serde_json::from_value(data)
                    .unwrap_or_else(|e| die(format!("bad undelete result: {e}")));
                let p = res.world.panes.iter().find(|p| p.id == res.pane);
                match p {
                    Some(pi) => println!(
                        "pane {} {} {} {} {}",
                        res.pane, pi.x, pi.y, pi.cols, pi.rows
                    ),
                    None => println!("pane {}", res.pane),
                }
            }
        }
        "blocks" => {
            let mut pane: Option<u32> = None;
            let mut limit: Option<u32> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--pane" => {
                        let v = take_val(&args, &mut i, "--pane");
                        pane = Some(parse_num(&v, "--pane"));
                    }
                    "--limit" => {
                        let v = take_val(&args, &mut i, "--limit");
                        limit = Some(parse_num(&v, "--limit"));
                    }
                    other => die(format!("unknown flag for blocks: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = BlocksParams {
                session: Some(cli.session.clone()),
                pane,
                limit,
            };
            let data = rpc(&sock, "blocks.list", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                let res: BlocksResult = serde_json::from_value(data)
                    .unwrap_or_else(|e| die(format!("bad blocks result: {e}")));
                for b in &res.blocks {
                    let exit = b
                        .exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let dur = b
                        .duration_ms
                        .map(|d| format!("{d}ms"))
                        .unwrap_or_else(|| "-".to_string());
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        b.id,
                        b.pane,
                        exit,
                        dur,
                        one_line(&b.cmd, 80)
                    );
                }
            }
        }
        "block" => {
            let mut id: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    other if other.starts_with("--") => {
                        die(format!("unknown flag for block: {other}"))
                    }
                    other => {
                        if id.is_none() {
                            id = Some(other.to_string());
                        } else {
                            die(format!("unexpected argument for block: {other}"));
                        }
                    }
                }
                i += 1;
            }
            let id = id.unwrap_or_else(|| die("block requires an id"));
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            let params = BlockGetParams {
                session: Some(cli.session.clone()),
                id,
            };
            let data = rpc(&sock, "block.get", serde_json::to_value(params).unwrap());
            if cli.json {
                println!("{data}");
            } else {
                let d: BlockDetail = serde_json::from_value(data)
                    .unwrap_or_else(|e| die(format!("bad block result: {e}")));
                let info = &d.info;
                println!("id: {}", info.id);
                println!("pane: {}", info.pane);
                println!("cmd: {}", info.cmd);
                println!("cwd: {}", info.cwd.as_deref().unwrap_or("-"));
                println!(
                    "exit: {}",
                    info.exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "-".to_string())
                );
                println!("started_ms: {}", info.started_ms);
                println!(
                    "ended_ms: {}",
                    info.ended_ms
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string())
                );
                println!(
                    "duration_ms: {}",
                    info.duration_ms
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string())
                );
                println!("running: {}", info.running);
                println!("output_lines: {}", info.output_lines);
                println!("--- output ---");
                println!("{}", d.output);
            }
        }
        "stats" => {
            let mut timeout_ms: u64 = 3000;
            let mut i = 1;
            while i < args.len() {
                if global_flag(&mut cli, &args, &mut i) {
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--timeout" => {
                        let v = take_val(&args, &mut i, "--timeout");
                        timeout_ms = parse_num(&v, "--timeout");
                    }
                    other => die(format!("unknown flag for stats: {other}")),
                }
                i += 1;
            }
            let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
            cmd_stats(&sock, &cli.session, timeout_ms);
        }
        other => die(format!("unknown command: {other}")),
    }
    let _ = Duration::from_millis(0);
}

/// Attach, wait for the first `stats` event and print it as JSON.
fn cmd_stats(sock: &PathBuf, session: &str, timeout_ms: u64) {
    let mut stream = UnixStream::connect(sock)
        .unwrap_or_else(|e| die(format!("connect {}: {e}", sock.display())));
    let req = Req {
        id: 1,
        method: "attach".into(),
        params: json!({"session": session, "cols": 80, "rows": 24}),
    };
    let mut line = serde_json::to_string(&req).unwrap_or_else(|e| die(format!("encode: {e}")));
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .unwrap_or_else(|e| die(format!("write: {e}")));
    stream.flush().ok();
    stream
        .set_read_timeout(Some(Duration::from_millis(50)))
        .ok();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut reader = BufReader::new(stream);
    let mut buf = String::new();
    loop {
        if Instant::now() >= deadline {
            die("timeout waiting for stats event");
        }
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => die("connection closed before stats event"),
            Ok(_) => {
                let t = buf.trim();
                if t.is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(t) {
                    if v.get("event").and_then(|e| e.as_str()) == Some("stats") {
                        println!("{}", v.get("data").cloned().unwrap_or(Value::Null));
                        return;
                    }
                }
            }
            Err(_) => continue,
        }
    }
}
