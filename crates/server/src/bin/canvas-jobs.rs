//! Standalone worker. Use a locked PID file and a private control socket
//! so a stale PID can never signal an unrelated process.
#[path = "canvas-jobs/pools.rs"]
mod pools;
use canvas_jobs::{periodic, worker};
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
    let mut config = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => config = Some(PathBuf::from(args.next().ok_or("missing config file")?)),
            "--no-tail" => {}
            "-p" | "--pid" => dir = args.next().ok_or("missing PID directory")?.into(),
            "-h" | "--help" => break,
            "start" | "stop" | "status" | "restart" | "run" | "drain" | "audit" if command.is_none() => {
                command = Some(arg)
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let Some(command) = command else {
        println!("canvas-jobs [--config FILE] [--pid DIR] [--no-tail] start|stop|restart|status|run|drain|audit");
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
            let mut spawn = Command::new(env::current_exe()?);
            if let Some(config) = config {
                spawn.arg("--config").arg(config);
            }
            let mut child = spawn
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
                .block_on(tokio::task::LocalSet::new().run_until(run(&dir, &socket, &command, config.as_deref())));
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

async fn run(dir: &Path, socket: &Path, command: &str, config: Option<&Path>) -> Result<()> {
    let app = canvas_server::boot().await?;
    let name = format!(
        "{}:{}",
        env::var("HOSTNAME").unwrap_or_else(|_| "rust".into()),
        std::process::id()
    );
    let frozen_now = app
        .test_mode
        .then(|| env::var("CANVAS_TEST_NOW").ok())
        .flatten()
        .and_then(|s| canvas_jobs::chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|dt| dt.naive_utc());
    let now_fn = move || frozen_now.unwrap_or_else(|| canvas_jobs::chrono::Utc::now().naive_utc());
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &now_fn,
    };
    let pool = pools::Pool::load(config, app.test_mode)?;
    match command {
        "audit" => return Ok(periodic::audit(&env).await?),
        "drain" => {
            let mut total = 0usize;
            for w in &pool.workers {
                while worker::run_in_pool(&env, &name, &w.queue, w.min, w.max).await? {
                    total += 1
                }
            }
            println!("{total}");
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
    if pool.audit {
        periodic::audit(&env).await?;
    }
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let mut tasks = tokio::task::JoinSet::new();
    for (index, w) in pool.workers.into_iter().enumerate() {
        let app = app.clone();
        let mut done = rx.clone();
        let worker_name = format!("{name}:{index}");
        tasks.spawn_local(async move {
            let env = worker::Env {
                pool: app.db.default_pool(),
                flags: &app.flags,
                local: app.test_mode,
                now: &|| canvas_jobs::chrono::Utc::now().naive_utc(),
            };
            while !*done.borrow() {
                match worker::run_in_pool(&env, &worker_name, &w.queue, w.min, w.max).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(e) => eprintln!("claim or finish job: {e}"),
                }
                tokio::select! {_=done.changed()=>break,_=tokio::time::sleep(Duration::from_millis(250))=>{}}
            }
        });
    }
    println!("ready");
    let mut audited = Instant::now();
    let mut stop = None;
    let mut failure = None;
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
        if pool.audit && audited.elapsed() >= Duration::from_secs(60) {
            if let Err(e) = periodic::audit(&env).await {
                eprintln!("periodic audit: {e}");
            }
            audited = Instant::now();
        }
        tokio::select! {
          _=term.recv()=>break,
          _=interrupt.recv()=>break,
          joined=tasks.join_next()=>{failure=Some(format!("worker stopped unexpectedly: {joined:?}"));break},
          _=tokio::time::sleep(Duration::from_millis(100))=>{}
        }
    }
    shutdown.send_replace(true);
    while let Some(joined) = tasks.join_next().await {
        if let Err(e) = joined {
            failure = Some(e.to_string())
        }
    }
    fs::remove_file(socket)?;
    pid.set_len(0)?;
    drop(pid);
    if let Some(mut client) = stop {
        writeln!(client, "stopped {name}")?;
    }
    if let Some(error) = failure {
        return Err(error.into());
    }
    Ok(())
}
