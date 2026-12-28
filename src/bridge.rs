use super::*;
use std::{path::Path, time::Duration};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;
pub type Secret = Zeroizing<String>;
#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Code,
    Password,
    Create,
}
pub enum Event {
    Ask(Step, oneshot::Sender<Secret>),
    Qr(usize, Vec<bool>),
    Progress(String),
    Ready(Vec<(String, Option<u64>)>, i32),
    History(Vec<(i32, String)>),
    Mounted,
    Done(String),
    Error(String),
    Closed,
}
pub type Events = mpsc::UnboundedSender<Event>;
pub struct Login {
    pub pass: Secret,
    pub api: i32,
    pub hash: Secret,
    pub phone: Secret,
    pub qr: bool,
    pub tx: Events,
}
impl Login {
    pub fn emit(&self, e: Event) {
        let _ = self.tx.send(e);
    }
    pub async fn ask(&self, which: Step) -> Result<Secret> {
        let (tx, rx) = oneshot::channel();
        self.emit(Event::Ask(which, tx));
        Ok(tokio::time::timeout(Duration::from_secs(300), rx).await??)
    }
}
pub enum Action {
    Mount(PathBuf, String, bool, Option<i32>),
    Stop,
    Refresh,
    Verify,
    History,
    Logout,
}
pub fn session_dir() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Tele2Rusted")
}
fn report(tx: &Events, idx: &Index, id: i32) {
    let _ = tx.send(Event::Ready(
        idx.iter()
            .map(|(k, v)| (k.clone(), (!v.dir()).then_some(v.size)))
            .collect(),
        id,
    ));
}
fn explain(e: &anyhow::Error) -> String {
    let msg = e.to_string().to_lowercase();
    for (key, description) in [
        ("wrong password", "Неверная фраза диска или файл повреждён."),
        ("already open", "Диск уже открыт в другом процессе."),
        ("invalid code", "Неверный код Telegram. Повторите вход."),
        ("invalid password", "Неверный пароль Telegram."),
        (
            "revoked",
            "Сеанс отозван. Переместите session.bin из папки приложения и войдите заново.",
        ),
        ("flood", "Telegram ограничил запросы. Повторите позже."),
        ("api_id", "Проверьте API ID и API hash."),
        ("phone_number", "Проверьте номер телефона."),
        ("qr expired", "Срок QR-кода истёк. Повторите вход."),
        (
            "channel",
            "Нужен один закрытый канал Tele2Rusted без связанной группы.",
        ),
        (
            "rclone",
            "Не удалось подключить диск. Проверьте rclone, WinFsp и букву диска.",
        ),
        ("incomplete", "Обнаружен неполный файл."),
        ("damaged", "Проверка целостности не пройдена."),
        ("not authorized", "Telegram не подтвердил вход."),
        (
            "index missing",
            "Индекс не найден. Проверьте канал Tele2Rusted.",
        ),
        ("timed out", "Время ожидания истекло. Повторите вход."),
        ("download", "Не удалось получить блок файла."),
    ] {
        if msg.contains(key) {
            return description.into();
        }
    }
    "Операция не выполнена. Проверьте соединение и данные входа.".into()
}
pub fn start(login: Login, mut rx: mpsc::UnboundedReceiver<Action>) -> tokio::task::AbortHandle {
    let tx = login.tx.clone();
    let run = tokio::spawn(async move { session(login, &mut rx).await });
    let abort = run.abort_handle();
    tokio::spawn(async move {
        match run.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = tx.send(Event::Error(explain(&e)));
            }
            Err(_) => {
                let _ = tx.send(Event::Error(
                    "Ошибка клиента Telegram. Повторите вход.".into(),
                ));
            }
        }
        let _ = tx.send(Event::Closed);
    });
    abort
}
async fn session(login: Login, rx: &mut mpsc::UnboundedReceiver<Action>) -> Result<()> {
    let dir = session_dir();
    ensure!(dir.is_absolute(), "Invalid directory");
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("drive.lock"))?;
    lock.try_lock().context("Drive already open")?;
    let path = dir.join("session.bin");
    let tx = login.tx.clone();
    let (cloud, mut idx, mut id) = Cloud::connect(&path, false, None, false, Some(&login)).await?;
    drop(login);
    let cloud = Arc::new(cloud);
    report(&tx, &idx, id);
    while let Some(action) = rx.recv().await {
        let logout = matches!(action, Action::Logout);
        let result: Result<&str> = async {
            match action {
                Action::Mount(exe, l, cache, snap) => {
                    (idx, id) = cloud.revision(snap).await?;
                    report(&tx, &idx, id);
                    let drive = Arc::new(dav::Drive {
                        cloud: cloud.clone(),
                        host: String::new(),
                        auth: String::new(),
                        version: RwLock::new((std::mem::take(&mut idx), id)),
                        readonly: snap.is_some(),
                        writer: Mutex::new(()),
                        readers: Arc::new(Semaphore::new(4)),
                    });
                    let result = mount(drive, &exe, &l, cache, rx, &tx).await;
                    (idx, id) = cloud.revision(None).await?;
                    report(&tx, &idx, id);
                    result?;
                    Ok("Диск отключён")
                }
                Action::Verify => {
                    (idx, id) = cloud.revision(None).await?;
                    report(&tx, &idx, id);
                    for (i, e) in idx.values().enumerate() {
                        if let Some(parts) = &e.parts {
                            let _ = tx.send(Event::Progress(format!(
                                "Проверка  {} / {}",
                                i + 1,
                                idx.len()
                            )));
                            let mut total = 0;
                            for p in parts {
                                let n = cloud.get(p).await.context("Download failed")?.len() as u64;
                                ensure!(
                                    n == (e.size - total).min(cloud::CHUNK as u64),
                                    "Incomplete block"
                                );
                                total += n
                            }
                            ensure!(total == e.size, "Incomplete file")
                        }
                    }
                    Ok("Все файлы проверены")
                }
                Action::Refresh => {
                    (idx, id) = cloud.revision(None).await?;
                    report(&tx, &idx, id);
                    Ok("Индекс обновлён")
                }
                Action::History => {
                    let _ = tx.send(Event::History(cloud.versions().await?));
                    Ok("История загружена")
                }
                Action::Logout => {
                    cloud.sign_out().await?;
                    std::fs::remove_file(&path)?;
                    Ok("Сеанс завершён")
                }
                Action::Stop => Ok("Диск отключён"),
            }
        }
        .await;
        match result {
            Ok(s) => {
                let _ = tx.send(Event::Done(s.into()));
                if logout {
                    break;
                }
            }
            Err(e) => {
                let _ = tx.send(Event::Error(explain(&e)));
            }
        }
    }
    Ok(())
}

async fn mount(
    mut drive: Arc<dav::Drive>,
    exe: &Path,
    l: &str,
    cache: bool,
    rx: &mut mpsc::UnboundedReceiver<Action>,
    tx: &Events,
) -> Result<()> {
    ensure!(
        exe.is_absolute()
            && exe.is_file()
            && exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("rclone.exe"))
            && letter(l),
        "Invalid rclone path"
    );
    let root = PathBuf::from(format!("{l}\\"));
    ensure!(!root.exists(), "rclone drive letter occupied");
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let host = socket.local_addr()?.to_string();
    let token = URL_SAFE_NO_PAD.encode(vault::random::<32>());
    let d = Arc::get_mut(&mut drive).context("Drive busy")?;
    d.auth = format!("Bearer {token}");
    d.host = host.clone();
    let app = axum::Router::new()
        .fallback(dav::handle)
        .with_state(drive.clone());
    let mut cmd = mount_command(exe, &host, &token, l, drive.readonly, cache, &session_dir());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.kill_on_drop(true).spawn().context("rclone startup")?;
    let mut server = tokio::spawn(async move { axum::serve(socket, app).await });
    let mut interval = tokio::time::interval(Duration::from_millis(650));
    let mut active = false;
    let mut last = 0;
    let deadline = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(deadline);
    let result = loop {
        tokio::select! {
        _=&mut deadline,if !active=>break Err(anyhow::anyhow!("rclone timeout")),
        _=&mut server=>break Err(anyhow::anyhow!("rclone server stopped")),
        _=child.wait()=>break Err(anyhow::anyhow!("rclone stopped")),
        _=interval.tick()=>{
        if !active && tokio::fs::metadata(&root).await.is_ok(){active=true;let _=tx.send(Event::Mounted);}
        let v=drive.version.read().await;
        if last!=v.1 {last=v.1;report(tx,&v.0,v.1)}
        },
        action=rx.recv()=>{if matches!(action,Some(Action::Stop)|None){
        let _=tx.send(Event::Progress("Завершение записи…".into()));
        let _guard=drive.writer.lock().await;
        break child.kill().await.context("rclone stop")
        }}
        }
    };
    server.abort();
    result
}
