//! Standalone worker. Use a locked PID file and a private control socket
//! so a stale PID can never signal an unrelated process.
use canvas_jobs::{periodic, queue::RUST_QUEUE, ruby::CANVAS_QUEUE, worker};
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio::signal::unix::{SignalKind, signal};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let mut dir = PathBuf::from("tmp/pids");
    let mut command = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--pid" => dir = args.next().ok_or("missing PID directory")?.into(),
            "-h" | "--help" => break,
            "start" | "stop" | "status" | "restart" | "run" | "drain" | "audit" if command.is_none() => {
                command = Some(arg)
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let Some(command) = command else {
        println!("canvas-jobs [--pid DIR] start|stop|restart|status|run|drain|audit");
        return Ok(());
    };
    let socket = dir.join("canvas-jobs.sock");
    match command.as_str() {
        "status" => control(&socket, "status"),
        "stop" => control(&socket, "stop"),
        "start" | "restart" => {
            if command == "restart" && socket.exists() {
                match control(&socket, "stop") {
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
                    result => result?,
                }
            }
            fs::create_dir_all(&dir)?;
            let log = File::options()
                .create(true)
                .append(true)
                .open(dir.join("canvas-jobs.log"))?;
            let mut child = Command::new(env::current_exe()?)
                .arg("run")
                .arg("--pid")
                .arg(dir)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(log)
                .spawn()?;
            let mut line = String::new();
            BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
            if line.trim() != "ready" {
                return Err(format!("worker startup failed ({})", child.wait()?).into());
            }
            println!("started {}", child.id());
            Ok(())
        }
        _ => {
            return tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(run(&dir, &socket, &command));
        }
    }?;
    Ok(())
}

fn control(path: &Path, command: &str) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(path)?;
    writeln!(stream, "{command}")?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.is_empty() {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    print!("{line}");
    Ok(())
}

async fn run(dir: &Path, socket: &Path, command: &str) -> Result<()> {
    let app = canvas_server::boot().await?;
    let name = format!(
        "{}:{}",
        env::var("HOSTNAME").unwrap_or_else(|_| "rust".into()),
        std::process::id()
    );
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &|| canvas_jobs::chrono::Utc::now().naive_utc(),
    };
    match command {
        "audit" => return Ok(periodic::audit(&env).await?),
        "drain" => {
            println!("{}", worker::drain(&env, &name).await?);
            return Ok(());
        }
        _ => {}
    }
    fs::create_dir_all(dir)?;
    let mut pid = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("canvas-jobs.pid"))?;
    pid.try_lock().map_err(|_| "worker already running")?;
    pid.set_len(0)?;
    writeln!(pid, "{}", std::process::id())?;
    if socket.exists() {
        fs::remove_file(socket)?;
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    periodic::audit(&env).await?;
    println!("ready");
    let mut audited = Instant::now();
    let mut stop = None;
    let mut queues = [RUST_QUEUE, CANVAS_QUEUE].into_iter().cycle();
    let mut idle = false;
    loop {
        if let Ok((mut client, _)) = listener.accept() {
            client.set_read_timeout(Some(Duration::from_secs(1)))?;
            let mut line = String::new();
            if BufReader::new(&client).read_line(&mut line).is_ok() {
                if line.trim() == "stop" {
                    stop = Some(client);
                    break;
                }
                let _ = writeln!(client, "running {name}");
            }
        }
        if audited.elapsed() >= Duration::from_secs(60) {
            if let Err(e) = periodic::audit(&env).await {
                eprintln!("periodic audit: {e}");
            }
            audited = Instant::now();
        }
        let wait = if idle {
            Duration::from_millis(250)
        } else {
            Duration::ZERO
        };
        tokio::select! {
            biased;
            _ = term.recv() => break,
            _ = interrupt.recv() => break,
            _ = tokio::time::sleep(wait) => {}
        }
        idle = match worker::run_one(&env, &name, queues.next().unwrap()).await {
            Ok(ran) => !ran,
            Err(e) => {
                eprintln!("claim or finish job: {e}");
                true
            }
        };
    }
    fs::remove_file(socket)?;
    pid.set_len(0)?;
    drop(pid);
    if let Some(mut client) = stop {
        writeln!(client, "stopped {name}")?;
    }
    Ok(())
}
