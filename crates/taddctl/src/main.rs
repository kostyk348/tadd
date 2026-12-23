//! taddctl — CLI client for the tadd daemon.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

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

fn main() {
    let mut cli = parse_cli();
    let args = &cli.args;
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        eprintln!(
            "usage: taddctl [--sock PATH] [--session main] [--json] <command> [flags]\n\
             commands: list | new [--name N] [--shell S] [--cwd D] [--cols N] [--rows N] |\n\
             snapshot [--scrollback] | send <text> | send-line <text> |\n\
             wait [--contains STR] [--idle MS] [--timeout MS] [--scrollback] |\n\
             resize --cols N --rows N | signal <int|term|kill|hup> | kill | ping"
        );
        std::process::exit(if args.is_empty() { 1 } else { 0 });
    }
    let cmd = args[0].as_str();
    let sock = cli.sock.clone().unwrap_or_else(default_sock_path);
    let session = cli.session.clone();

    match cmd {
        "ping" => {
            let req = Req {
                id: 1,
                method: "ping".into(),
                params: json!({}),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            } else {
                println!("pong");
            }
        }
        "list" => {
            let req = Req {
                id: 1,
                method: "session.list".into(),
                params: json!({}),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            } else {
                if let Some(list) = data.get("sessions").and_then(|v| v.as_array()) {
                    for s in list {
                        if let Ok(info) = serde_json::from_value::<SessionInfo>(s.clone()) {
                            println!(
                                "{}\t{}x{}\t{}\tpid={}\t{}\t{}",
                                info.name,
                                info.cols,
                                info.rows,
                                if info.alive { "alive" } else { "dead" },
                                info.pid,
                                info.shell,
                                info.title
                            );
                        }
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
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--name" => {
                        name = Some(take_val(args, &mut i, "--name"));
                    }
                    "--shell" => {
                        shell = Some(take_val(args, &mut i, "--shell"));
                    }
                    "--cwd" => {
                        cwd = Some(take_val(args, &mut i, "--cwd"));
                    }
                    "--cols" => {
                        let v = take_val(args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--json" => cli.json = true,
                    other => die(format!("unknown flag for new: {other}")),
                }
                i += 1;
            }
            let params = NewSessionParams {
                name,
                shell,
                cwd,
                cols,
                rows,
                argv: None,
                env: Vec::new(),
            };
            let req = Req {
                id: 1,
                method: "session.new".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            } else {
                println!(
                    "{}",
                    data.get("session").and_then(|v| v.as_str()).unwrap_or("")
                );
            }
        }
        "snapshot" => {
            let mut scrollback = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--scrollback" => scrollback = true,
                    "--json" => cli.json = true,
                    other => die(format!("unknown flag for snapshot: {other}")),
                }
                i += 1;
            }
            let params = SnapshotParams {
                session: session.clone(),
                scrollback,
            };
            let req = Req {
                id: 1,
                method: "snapshot".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            } else if scrollback {
                let text = data
                    .get("scrollback_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                println!("{}", text);
            } else {
                match serde_json::from_value::<Snapshot>(data) {
                    Ok(snap) => println!("{}", snap.frame.text()),
                    Err(e) => die(format!("bad snapshot: {e}")),
                }
            }
        }
        "send" | "send-line" => {
            if args.len() < 2 {
                die(format!("{cmd} requires text"));
            }
            let mut data = args[1].as_bytes().to_vec();
            if cmd == "send-line" {
                data.push(b'\r');
            }
            let params = InputParams {
                session: session.clone(),
                data,
            };
            let req = Req {
                id: 1,
                method: "input".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            }
        }
        "wait" => {
            let mut contains: Option<String> = None;
            let mut idle: Option<u64> = None;
            let mut timeout: u64 = 5000;
            let mut scrollback = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--contains" => {
                        contains = Some(take_val(args, &mut i, "--contains"));
                    }
                    "--idle" => {
                        let v = take_val(args, &mut i, "--idle");
                        idle = Some(parse_num(&v, "--idle"));
                    }
                    "--timeout" => {
                        let v = take_val(args, &mut i, "--timeout");
                        timeout = parse_num(&v, "--timeout");
                    }
                    "--scrollback" => scrollback = true,
                    "--json" => cli.json = true,
                    other => die(format!("unknown flag for wait: {other}")),
                }
                i += 1;
            }
            if contains.is_none() && idle.is_none() {
                die("wait requires --contains or --idle");
            }
            let mut params = serde_json::to_value(WaitParams {
                session: session.clone(),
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
            let req = Req {
                id: 1,
                method: "wait".into(),
                params,
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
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
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--cols" => {
                        let v = take_val(args, &mut i, "--cols");
                        cols = Some(parse_num(&v, "--cols"));
                    }
                    "--rows" => {
                        let v = take_val(args, &mut i, "--rows");
                        rows = Some(parse_num(&v, "--rows"));
                    }
                    "--json" => cli.json = true,
                    other => die(format!("unknown flag for resize: {other}")),
                }
                i += 1;
            }
            let params = ResizeParams {
                session: session.clone(),
                cols: cols.unwrap_or_else(|| die("resize requires --cols")),
                rows: rows.unwrap_or_else(|| die("resize requires --rows")),
            };
            let req = Req {
                id: 1,
                method: "resize".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            }
        }
        "signal" => {
            if args.len() < 2 {
                die("signal requires a name (int|term|kill|hup)");
            }
            let params = SignalParams {
                session: session.clone(),
                signal: args[1].clone(),
            };
            let req = Req {
                id: 1,
                method: "signal".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            }
        }
        "kill" => {
            let params = SessionRef {
                session: session.clone(),
            };
            let req = Req {
                id: 1,
                method: "session.kill".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            }
        }
        "detach" => {
            let params = SessionRef {
                session: session.clone(),
            };
            let req = Req {
                id: 1,
                method: "detach".into(),
                params: serde_json::to_value(params).unwrap_or(Value::Null),
            };
            let data = ok_or_die(send_request(&sock, &req));
            if cli.json {
                println!("{}", data);
            }
        }
        other => die(format!("unknown command: {other}")),
    }
    let _ = Duration::from_millis(0);
}
