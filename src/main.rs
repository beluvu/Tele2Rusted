#![cfg_attr(all(windows, not(feature = "console")), windows_subsystem = "windows")]
#![forbid(unsafe_code)]
mod art;
mod bridge;
mod cloud;
mod dav;
mod gui;
mod index;
mod qr;
mod vault;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use cloud::Cloud;
use index::Index;
use std::{env, path::PathBuf, sync::Arc};
use tokio::{
    net::TcpListener,
    process::Command,
    sync::{Mutex, RwLock, Semaphore},
};

const USAGE: &str = "Tele2Rusted 0.2 • encrypted Telegram drive
  tele2rusted init
  tele2rusted mount T: [--cache]
  tele2rusted history
  tele2rusted snapshot T: ID
  tele2rusted list
  tele2rusted verify
Set T2R_RCLONE to the absolute path of rclone.exe before mounting.
Use a private channel and one writer. Keep separate backups.";

fn letter(s: &str) -> bool {
    s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.ends_with(':')
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args == ["--login"] {
        return gui::run();
    }
    let command = args.first().map_or("", String::as_str);
    if matches!(command, "" | "--help" | "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let mut exe = PathBuf::new();
    let snapshot = if command == "snapshot" {
        ensure!(args.len() == 3 && letter(&args[1]), USAGE);
        let id = args[2].parse::<i32>()?;
        ensure!(id > 0, USAGE);
        Some(id)
    } else {
        None
    };
    if command == "mount" || snapshot.is_some() {
        ensure!(
            (args.len() == 2 || args.len() == 3 && (args[2] == "--cache" || snapshot.is_some()))
                && letter(&args[1]),
            USAGE
        );
        exe = env::var_os("T2R_RCLONE").context("Set T2R_RCLONE")?.into();
        ensure!(
            exe.is_absolute()
                && exe.is_file()
                && exe
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
            "Expected absolute path to rclone.exe"
        );
    } else {
        ensure!(
            matches!(command, "init" | "list" | "verify" | "history") && args.len() == 1,
            USAGE
        )
    }
    let dir = PathBuf::from(env::var_os("LOCALAPPDATA").context("Windows LOCALAPPDATA missing")?)
        .join("Tele2Rusted");
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("drive.lock"))?;
    lock.try_lock().context("Drive is already open")?;
    let (cloud, idx, id) = Cloud::connect(
        &dir.join("session.bin"),
        command == "init",
        snapshot,
        command == "history",
        None,
    )
    .await?;
    if command == "init" {
        println!("Drive initialized.");
        return Ok(());
    }
    if command == "history" {
        return Ok(());
    }
    if command != "mount" && snapshot.is_none() {
        for (name, e) in &idx {
            println!("{:12}  {:?}", e.size, name);
            if command == "verify"
                && let Some(parts) = &e.parts
            {
                let mut total = 0;
                for p in parts {
                    let n = cloud.get(p).await?.len();
                    ensure!(
                        n as u64 == (e.size - total).min(cloud::CHUNK as u64),
                        "Incorrect part length"
                    );
                    total += n as u64
                }
                ensure!(total == e.size, "Incomplete file")
            }
        }
        println!("{} entries", idx.len());
        return Ok(());
    }
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let host = socket.local_addr()?.to_string();
    let token = URL_SAFE_NO_PAD.encode(vault::random::<32>());
    let drive = Arc::new(dav::Drive {
        cloud: Arc::new(cloud),
        readonly: snapshot.is_some(),
        host: host.clone(),
        auth: format!("Bearer {token}"),
        version: RwLock::new((idx, id)),
        writer: Mutex::new(()),
        readers: Arc::new(Semaphore::new(4)),
    });
    let app = axum::Router::new().fallback(dav::handle).with_state(drive);
    let server = tokio::spawn(async move { axum::serve(socket, app).await });
    let mut child = mount_command(
        &exe,
        &host,
        &token,
        &args[1],
        snapshot.is_some(),
        args.len() == 3,
        &dir,
    );
    let mut mount = child.kill_on_drop(true).spawn()?;
    println!(
        "Starting {} • Wait for writes to finish before pressing Ctrl+C.",
        args[1]
    );
    tokio::select! {
    result=server=>{result??;anyhow::bail!("Server stopped")}
    result=mount.wait()=>{ensure!(result?.success(),"rclone exited with an error")}
    _=tokio::signal::ctrl_c()=>{let _=tokio::time::timeout(std::time::Duration::from_secs(30),mount.wait()).await;}
    }
    Ok(())
}
#[test]
fn letters() {
    assert!(letter("T:"));
    assert!(!letter("T:/"));
    assert!(!letter("--"))
}

fn client(exe: &std::path::Path, host: &str, token: &str) -> Command {
    let mut child = Command::new(exe);
    for (k, _) in env::vars_os() {
        if k.to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("RCLONE_")
        {
            child.env_remove(k);
        }
    }
    child
        .env("RCLONE_CONFIG_T2R_TYPE", "webdav")
        .env("RCLONE_CONFIG_T2R_VENDOR", "other")
        .env("RCLONE_CONFIG_T2R_URL", format!("http://{host}/"))
        .env("RCLONE_CONFIG_T2R_BEARER_TOKEN", token)
        .env("NO_PROXY", "127.0.0.1");
    child
}
#[cfg(test)]
mod integration;

fn mount_command(
    exe: &std::path::Path,
    host: &str,
    token: &str,
    letter: &str,
    snapshot: bool,
    cache: bool,
    dir: &std::path::Path,
) -> Command {
    let mut child = client(exe, host, token);
    child.args([
        "mount",
        "t2r:",
        letter,
        "--config",
        "NUL",
        "--volname",
        "Tele2Rusted",
        "--dir-cache-time",
        "10s",
        "--timeout",
        "30m",
        "--vfs-cache-mode",
    ]);
    if snapshot {
        child.args(["off", "--read-only"]);
    } else if cache {
        child.args([
            "writes",
            "--vfs-cache-max-size",
            "2G",
            "--vfs-cache-max-age",
            "10m",
        ]);
        child.arg("--cache-dir").arg(
            dir.join("cache")
                .join(URL_SAFE_NO_PAD.encode(vault::random::<16>())),
        );
    } else {
        child.arg("off");
    }

    child
}
