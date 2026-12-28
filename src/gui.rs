use crate::{
    art::*,
    bridge::{self, Event as Notice, *},
};
use eframe::egui::*;
use std::{path::PathBuf, time::Duration};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroize;

pub fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1080., 716.])
            .with_min_inner_size([910., 620.])
            .with_title("Tele2Rusted")
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Tele2Rusted",
        options,
        Box::new(|cc| {
            install(&cc.egui_ctx);
            Ok(Box::new(Desktop::new()))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
#[derive(Default)]
struct Form {
    pass: String,
    again: String,
    api: String,
    hash: String,
    phone: String,
    answer: String,
    phone_mode: bool,
}
impl Form {
    fn clear(&mut self) {
        for s in [
            &mut self.pass,
            &mut self.again,
            &mut self.api,
            &mut self.hash,
            &mut self.phone,
            &mut self.answer,
        ] {
            s.zeroize()
        }
    }
    fn validate(&self, saved: bool) -> Result<(), &'static str> {
        if self.pass.chars().count() < 12 {
            return Err("Введите фразу длиной от 12 символов.");
        }
        if saved {
            return Ok(());
        }
        if self.pass != self.again {
            return Err("Парольные фразы не совпадают.");
        }
        if self.api.trim().parse::<i32>().unwrap_or_default() <= 0 {
            return Err("API ID должен быть положительным числом.");
        }
        let h = self.hash.trim();
        if h.len() != 32 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Проверьте API hash. Нужно 32 символа от 0 до 9 и от a до f.");
        }
        let n = self.phone.trim();
        if self.phone_mode
            && (!n.starts_with('+')
                || !(8..=16).contains(&n.len())
                || !n[1..].bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("Введите номер с кодом страны, без пробелов.");
        }
        Ok(())
    }
}
impl Drop for Form {
    fn drop(&mut self) {
        self.clear()
    }
}
#[derive(PartialEq, Clone, Copy)]
enum View {
    Home,
    Disk,
    Sync,
    History,
    Settings,
    About,
    Auth,
}
use View::*;
struct Desktop {
    view: View,
    form: Form,
    saved: bool,
    online: bool,
    mounted: bool,
    mounting: bool,
    working: bool,
    qr: Option<(usize, Vec<bool>)>,
    prompt: Option<(Step, oneshot::Sender<Secret>)>,
    job: Option<tokio::task::AbortHandle>,
    tx: Option<mpsc::UnboundedSender<Action>>,
    rx: Option<mpsc::UnboundedReceiver<Notice>>,
    status: String,
    error: bool,
    log: Vec<String>,
    files: Vec<(String, Option<u64>)>,
    id: i32,
    history: Vec<(i32, String)>,
    letter: String,
    exe: String,
    cache: bool,
    confirm: bool,
    logout: bool,
    query: String,
    readonly: bool,
}
fn size(n: u64) -> String {
    if n < 1024 {
        return format!("{n} Б");
    }
    let mut x = n as f64;
    for unit in ["КБ", "МБ", "ГБ", "ТБ"] {
        x /= 1024.;
        if x < 1024. || unit == "ТБ" {
            return format!("{x:.1} {unit}");
        }
    }
    String::new()
}
fn configured() -> bool {
    session_dir().join("session.bin").is_file()
}
fn input(ui: &mut Ui, r: Rect, s: &mut String, hint: &str, hide: bool) -> bool {
    let id = ui.make_persistent_id((hint, r.top().to_bits()));
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(
        r,
        9,
        PAPER,
        Stroke::new(
            if focused { 1.8_f32 } else { 1.0_f32 },
            if focused { ORANGE } else { LINE },
        ),
        StrokeKind::Inside,
    );
    let resp = ui.put(
        r.shrink2(vec2(12., 6.)),
        TextEdit::singleline(s)
            .id(id)
            .hint_text(hint)
            .password(hide)
            .font(font(16., false))
            .frame(false)
            .vertical_align(Align::Center)
            .char_limit(1024)
            .desired_width(r.width() - 24.),
    );
    resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}
impl Desktop {
    fn new() -> Self {
        let exe = std::env::var("T2R_RCLONE").unwrap_or_default();
        let saved = configured();
        Self {
            view: if std::env::args().nth(1).as_deref() == Some("--login") {
                Auth
            } else {
                Home
            },
            form: Form::default(),
            saved,
            online: false,
            mounted: false,
            mounting: false,
            working: false,
            qr: None,
            prompt: None,
            job: None,
            tx: None,
            rx: None,
            status: String::new(),
            error: false,
            log: vec![],
            files: vec![],
            id: 0,
            history: vec![],
            letter: "T:".into(),
            exe,
            cache: false,
            confirm: false,
            logout: false,
            query: String::new(),
            readonly: false,
        }
    }
    fn note(&mut self, s: &str, error: bool) {
        self.status = s.into();
        self.error = error;
        if self.log.first().is_none_or(|v| v != s) {
            self.log.insert(0, s.into());
            self.log.truncate(20)
        }
    }
    fn go(&mut self, v: View) {
        self.confirm = false;
        self.logout = false;
        if self.view == Auth && v != Auth && !self.online {
            self.cancel()
        }
        self.view = v;
        if v == History && self.online && !self.working && !self.mounting {
            self.send(Action::History, "Загрузка истории…")
        }
    }
    fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort()
        }
        self.form.clear();
        self.qr = None;
        self.prompt = None;
        self.rx = None;
        self.tx = None;
        self.working = false;
        self.status.clear();
        self.saved = configured();
        self.error = false
    }
    fn begin(&mut self) {
        let f = &mut self.form;
        if let Err(msg) = f.validate(self.saved) {
            self.note(msg, true);
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let (send, commands) = mpsc::unbounded_channel();
        let login = Login {
            pass: Secret::new(std::mem::take(&mut f.pass)),
            api: f.api.trim().parse().unwrap_or_default(),
            hash: Secret::new(f.hash.trim().into()),
            phone: Secret::new(f.phone.trim().into()),
            qr: !f.phone_mode,
            tx,
        };
        f.clear();
        self.rx = Some(rx);
        self.tx = Some(send);
        self.working = true;
        self.job = Some(bridge::start(login, commands));
        self.note("Подключение к Telegram…", false)
    }
    fn send(&mut self, cmd: Action, msg: &str) {
        if let Some(tx) = &self.tx
            && tx.send(cmd).is_ok()
        {
            self.working = true;
            self.note(msg, false)
        }
    }
    fn mount(&mut self, snap: Option<i32>) {
        if !self.online {
            self.go(Auth);
            return;
        }
        let exe = PathBuf::from(self.exe.trim().trim_matches('"'));
        if !exe.is_absolute()
            || !exe.is_file()
            || !exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("rclone.exe"))
        {
            self.go(Settings);
            self.note("Укажите полный путь к официальному rclone.exe.", true);
            return;
        }
        if !crate::letter(&self.letter) || PathBuf::from(format!("{}\\", self.letter)).exists() {
            self.go(Settings);
            self.note("Выберите свободную букву диска.", true);
            return;
        }
        self.readonly = snap.is_some();
        self.mounting = true;
        self.go(Home);
        self.send(
            Action::Mount(exe, self.letter.clone(), self.cache, snap),
            "Подключение диска…",
        )
    }
    fn poll(&mut self) {
        while let Some(e) = self.rx.as_mut().and_then(|r| r.try_recv().ok()) {
            match e {
                Notice::Qr(n, data) => {
                    self.qr = Some((n, data));
                    self.status.clear()
                }
                Notice::Ask(step, tx) => {
                    self.qr = None;
                    self.prompt = Some((step, tx));
                    self.form.answer.zeroize();
                    self.status.clear()
                }
                Notice::Progress(s) => {
                    self.qr = None;
                    self.status = s
                }
                Notice::Ready(files, id) => {
                    if !self.online {
                        self.online = true;
                        self.saved = true;
                        self.working = false;
                        self.qr = None;
                        self.prompt = None;
                        self.view = Home;
                        self.note("Вход в Telegram выполнен", false)
                    } else if self.mounted && self.id != id {
                        self.note("Изменения сохранены в Telegram", false)
                    }
                    self.files = files;
                    self.id = id;
                }
                Notice::History(h) => self.history = h,
                Notice::Mounted => {
                    self.mounted = true;
                    self.working = false;
                    self.note("Диск подключён", false)
                }

                Notice::Done(s) => {
                    self.working = false;
                    self.mounting = false;
                    self.mounted = false;
                    self.note(&s, false)
                }
                Notice::Error(s) => {
                    self.working = false;
                    self.mounting = false;
                    self.mounted = false;
                    self.qr = None;
                    self.prompt = None;
                    self.note(&s, true)
                }
                Notice::Closed => {
                    self.tx = None;
                    self.rx = None;
                    self.job = None;
                    self.working = false;
                    self.mounting = false;
                    self.mounted = false;
                    self.form.clear();
                    self.saved = configured();
                    self.files.clear();
                    self.history.clear();
                    self.query.zeroize();
                    if self.online {
                        self.online = false;
                        self.view = Home
                    }
                }
            }
        }
    }
    fn sidebar(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let p = ui.painter().clone();
        p.rect_filled(box_at(0., 0., w, h), 0, SIDE);
        p.vline(w, 0.0..=h, Stroke::new(1.0f32, LINE));
        plane(&p, pos2(39., 47.), 21., ORANGE);
        txt(&p, 71., 39., "Tele2Rusted", 21., true, INK);
        txt(&p, 71., 61., "Виртуальный диск", 13., false, SUB);
        for (i, (v, name)) in [
            (Home, "Главная"),
            (Disk, "Мой диск"),
            (Sync, "Синхронизация"),
            (History, "История"),
            (Settings, "Настройки"),
            (About, "О программе"),
        ]
        .iter()
        .enumerate()
        {
            let y = 110. + i as f32 * 52.;
            let r = box_at(14., y, w - 28., 45.);
            let res = ui
                .interact(r, Id::new(i), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let sel = *v == self.view;
            if sel || res.hovered() {
                p.rect_filled(r, 11, if sel { TINT } else { PAPER });
            }
            glyph(&p, pos2(39., y + 22.), i, if sel { RUST } else { SUB });
            txt(
                &p,
                64.,
                y + 22.,
                name,
                16.,
                sel,
                if sel { RUST } else { INK },
            );
            if res.clicked() {
                self.go(*v)
            }
        }
        let r = box_at(15., h - 150., w - 30., 57.);
        card(&p, r, 13, PAPER);
        plane(&p, pos2(42., r.center().y), 16., INK);
        txt(&p, 68., h - 132., "Telegram", 15., true, INK);
        txt(
            &p,
            68.,
            h - 111.,
            if self.online {
                "Вход выполнен"
            } else if self.saved {
                "Сеанс заблокирован"
            } else {
                "Войти в аккаунт"
            },
            13.,
            false,
            SUB,
        );
        if ui
            .interact(r, Id::new("account"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
        {
            self.go(if self.online { Settings } else { Auth })
        }
        p.hline(20.0..=w - 20., h - 75., Stroke::new(1.0f32, LINE));
        txt(&p, 24., h - 51., "Автор оригинала", 13., false, SUB);
        txt(&p, 24., h - 29., "Xerife Tech", 16., true, INK);
    }
    fn home(&mut self, ui: &mut Ui, x: f32, w: f32, h: f32) {
        let p = ui.painter().clone();
        let r = box_at(x, 28., w, 215.);
        card(&p, r, 21, Color32::from_rgb(255, 244, 227));
        hero(&p, r);
        let a = txt(&p, x + 26., 77., "Tele2", 43., true, INK);
        txt(&p, a.right(), 77., "Rusted", 43., true, RUST);
        txt(
            &p,
            x + 28.,
            125.,
            "Ваши файлы в Telegram прямо в Проводнике",
            if w < 715. { 16. } else { 18. },
            false,
            SUB,
        );
        let label = if self.mounted {
            "Отключить диск"
        } else if self.mounting {
            "Отменить"
        } else if self.online {
            "Подключить диск"
        } else if self.saved {
            "Разблокировать"
        } else {
            "Войти в Telegram"
        };
        if button(
            ui,
            box_at(x + 27., 161., 185., 48.),
            label,
            true,
            !self.working || self.mounting,
        ) {
            if self.mounting {
                self.confirm = true
            } else {
                self.mount(None)
            }
        }
        if button(
            ui,
            box_at(x + 223., 161., 147., 48.),
            if self.mounted {
                "Открыть диск"
            } else {
                "Настройки"
            },
            false,
            true,
        ) {
            if self.mounted {
                self.open()
            } else {
                self.go(Settings)
            }
        }
        let y = 261.;
        card(&p, box_at(x, y, w, 97.), 17, PAPER);
        p.rect_filled(box_at(x + 19., y + 19., 59., 59.), 14, MILK);
        glyph(&p, pos2(x + 48., y + 49.), 1, RUST);
        txt(
            &p,
            x + 97.,
            y + 34.,
            format!("Tele2Rusted  ({})", self.letter),
            21.,
            true,
            INK,
        );
        let col = if self.mounted { GREEN } else { SUB };
        p.circle_filled(
            pos2(x + 102., y + 65.),
            4.,
            if self.mounted { GREEN } else { ORANGE },
        );
        txt(
            &p,
            x + 115.,
            y + 64.,
            if self.mounted {
                if self.readonly {
                    "Снимок • только чтение"
                } else {
                    "Подключён"
                }
            } else if self.mounting {
                "Подключение…"
            } else {
                "Не подключён"
            },
            15.,
            false,
            col,
        );
        let total = self.files.iter().filter_map(|x| x.1).sum::<u64>();
        txt(
            &p,
            x + w - 164.,
            y + 32.,
            "Занято на диске",
            14.,
            false,
            SUB,
        );
        txt(
            &p,
            x + w - 164.,
            y + 63.,
            if self.online {
                size(total)
            } else {
                "—".into()
            },
            21.,
            true,
            INK,
        );
        let width = (w - 24.) / 3.;
        for (i, (icon, title, note, v)) in [
            (7, "Шифрование", "XChaCha20-Poly1305", About),
            (6, "Целостность", "Проверить файлы", Sync),
            (3, "Снимки", "Открыть историю", History),
        ]
        .iter()
        .enumerate()
        {
            let left = x + i as f32 * (width + 12.);
            let r = box_at(left, 375., width, 93.);
            let res = ui
                .interact(r, Id::new(("shortcut", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            card(&p, r, 14, if res.hovered() { TINT } else { PAPER });
            glyph(&p, pos2(left + 27., 406.), *icon, RUST);
            txt(&p, left + 48., 406., title, 16., true, INK);
            txt(&p, left + 18., 439., note, 14., false, SUB);
            if res.clicked() {
                self.go(*v)
            }
        }
        txt(&p, x, 500., "Последние операции", 20., true, INK);
        let n = (((h - 542.) / 44.) as usize).clamp(1, 4);
        let r = box_at(x, 523., w, 44. * n.min(self.log.len().max(1)) as f32 + 8.);
        card(&p, r, 14, PAPER);
        if self.log.is_empty() {
            txt(
                &p,
                x + 20.,
                549.,
                "Здесь появятся подключения и изменения файлов.",
                15.,
                false,
                SUB,
            );
        }
        for (i, s) in self.log.iter().take(n).enumerate() {
            let y = 549. + 44. * i as f32;
            if i > 0 {
                p.hline(x + 16.0..=x + w - 16., y - 22., Stroke::new(1.0f32, LINE));
            }
            glyph(&p, pos2(x + 26., y), 3, SUB);
            txt(
                &p,
                x + 49.,
                y,
                s,
                15.,
                false,
                if i == 0 && self.error { RUST } else { INK },
            );
        }
    }
    fn open(&self) {
        if self.mounted && crate::letter(&self.letter) {
            let _ = std::process::Command::new(r"C:\Windows\explorer.exe")
                .arg(format!("{}\\", self.letter))
                .spawn();
        }
    }
    fn auth(&mut self, ui: &mut Ui, x: f32, w: f32, h: f32) {
        let p = ui.painter().clone();
        let a = x + ((w - 550.) / 2.).max(0.);
        let width = 550_f32.min(w);
        let y = ((h - 600.) / 2.).max(6.);
        let b = a + 30.;
        let len = width - 60.;
        card(&p, box_at(a, y, width, 589.), 20, PAPER);
        plane(&p, pos2(b + 22., y + 48.), 22., INK);
        txt(
            &p,
            b + 60.,
            y + 46.,
            if self.saved && !self.working {
                "Разблокировать диск"
            } else {
                "Вход в Telegram"
            },
            27.,
            true,
            INK,
        );
        if let Some((step, _)) = &self.prompt {
            let (title, hint, desc) = match step {
                Step::Code => (
                    "Код подтверждения",
                    "Код Telegram",
                    "Введите код, полученный в Telegram или по SMS.",
                ),
                Step::Password => (
                    "Двухэтапная проверка",
                    "Пароль Telegram",
                    "Введите облачный пароль своего аккаунта Telegram.",
                ),
                Step::Create => (
                    "Создать диск?",
                    "",
                    "Будет создан зашифрованный индекс в закрытом канале.",
                ),
            };
            txt(&p, b, y + 128., title, 22., true, INK);
            txt(&p, b, y + 168., desc, 15., false, SUB);
            let create = *step == Step::Create;
            let submit = if create {
                txt(
                    &p,
                    b,
                    y + 214.,
                    "Канал Tele2Rusted будет создан, если его ещё нет.",
                    15.,
                    false,
                    SUB,
                );
                false
            } else {
                input(
                    ui,
                    box_at(b, y + 207., len, 47.),
                    &mut self.form.answer,
                    hint,
                    true,
                )
            };
            let valid = create || !self.form.answer.is_empty();
            if button(
                ui,
                box_at(b, y + 283., len, 46.),
                if create {
                    "Создать диск"
                } else {
                    "Подтвердить"
                },
                true,
                valid,
            ) || submit && valid
            {
                if let Some((_, tx)) = self.prompt.take() {
                    let _ = tx.send(Secret::new(std::mem::take(&mut self.form.answer)));
                }
                self.status = "Ожидаем ответ Telegram…".into()
            }
        } else if let Some((n, bits)) = &self.qr {
            txt(
                &p,
                b,
                y + 98.,
                "Откройте Telegram на телефоне",
                19.,
                true,
                INK,
            );
            txt(
                &p,
                b,
                y + 131.,
                "Настройки  →  Устройства  →  Подключить устройство",
                16.,
                false,
                SUB,
            );
            let unit = (285. / *n as f32).floor().max(1.);
            let left = (a + width / 2. - unit * *n as f32 / 2.).round();
            let top = (y + 184.).round();
            p.rect_filled(
                box_at(
                    left - 4. * unit,
                    top - 4. * unit,
                    (*n + 8) as f32 * unit,
                    (*n + 8) as f32 * unit,
                ),
                0,
                Color32::WHITE,
            );
            for (i, dark) in bits.iter().enumerate() {
                if *dark {
                    p.rect_filled(
                        box_at(
                            left + (i % *n) as f32 * unit,
                            top + (i / *n) as f32 * unit,
                            unit,
                            unit,
                        ),
                        0,
                        Color32::BLACK,
                    );
                }
            }
            txt(
                &p,
                b,
                y + 499.,
                "Не пересылайте этот QR-код. Он даёт доступ к аккаунту.",
                15.,
                true,
                RUST,
            );
        } else if self.working {
            ui.put(box_at(b, y + 161., 36., 36.), Spinner::new().color(ORANGE));
            txt(&p, b + 56., y + 180., &self.status, 17., false, INK);
        } else {
            let mut enter = false;
            if self.saved {
                txt(
                    &p,
                    b,
                    y + 122.,
                    "Сеанс Telegram сохранён на этом компьютере.",
                    17.,
                    false,
                    SUB,
                );
                txt(&p, b, y + 186., "Парольная фраза диска", 16., true, INK);
                enter = input(
                    ui,
                    box_at(b, y + 210., len, 45.),
                    &mut self.form.pass,
                    "Парольная фраза",
                    true,
                );
                txt(
                    &p,
                    b,
                    y + 292.,
                    "Эта фраза расшифровывает сеанс и файлы локально.",
                    15.,
                    false,
                    SUB,
                );
            } else {
                let half = (len - 12.) / 2.;
                if button(
                    ui,
                    box_at(b, y + 89., half, 40.),
                    "QR-код",
                    !self.form.phone_mode,
                    true,
                ) {
                    self.form.phone_mode = false
                }
                if button(
                    ui,
                    box_at(b + half + 12., y + 89., half, 40.),
                    "По телефону",
                    self.form.phone_mode,
                    true,
                ) {
                    self.form.phone_mode = true
                }
                txt(
                    &p,
                    b,
                    y + 159.,
                    "Ключи вашего приложения Telegram",
                    16.,
                    true,
                    INK,
                );
                if button(
                    ui,
                    box_at(b + len - 159., y + 142., 159., 32.),
                    "my.telegram.org",
                    false,
                    true,
                ) {
                    ui.ctx()
                        .open_url(OpenUrl::new_tab("https://my.telegram.org/apps"))
                }
                input(
                    ui,
                    box_at(b, y + 184., 133., 43.),
                    &mut self.form.api,
                    "API ID",
                    false,
                );
                input(
                    ui,
                    box_at(b + 145., y + 184., len - 145., 43.),
                    &mut self.form.hash,
                    "API hash",
                    true,
                );
                if self.form.phone_mode {
                    input(
                        ui,
                        box_at(b, y + 238., len, 42.),
                        &mut self.form.phone,
                        "Номер с кодом страны (+…)",
                        false,
                    );
                } else {
                    txt(
                        &p,
                        b,
                        y + 257.,
                        "Код появится после проверки ключей приложения.",
                        15.,
                        false,
                        SUB,
                    );
                }
                txt(&p, b, y + 309., "Парольная фраза диска", 16., true, INK);
                txt(
                    &p,
                    b,
                    y + 335.,
                    "От 12 символов. Для существующего диска введите прежнюю.",
                    14.,
                    false,
                    SUB,
                );
                input(
                    ui,
                    box_at(b, y + 357., len, 42.),
                    &mut self.form.pass,
                    "Фраза для шифрования",
                    true,
                );
                enter |= input(
                    ui,
                    box_at(b, y + 407., len, 42.),
                    &mut self.form.again,
                    "Повторите фразу",
                    true,
                );
            }
            if self.error {
                txt(&p, b, y + 468., &self.status, 14., false, RUST);
            }
            if button(
                ui,
                box_at(b, y + 489., len, 46.),
                if self.saved {
                    "Разблокировать"
                } else if self.form.phone_mode {
                    "Запросить код"
                } else {
                    "Получить QR-код"
                },
                true,
                true,
            ) || enter
            {
                self.begin()
            }
        }
        if button(
            ui,
            box_at(b, y + 545., len, 32.),
            if self.working {
                "Отменить вход"
            } else {
                "Назад"
            },
            false,
            true,
        ) {
            self.go(Home)
        }
    }
    fn settings(&mut self, ui: &mut Ui, x: f32, w: f32) {
        let p = ui.painter().clone();
        let left = x + 24.;
        card(&p, box_at(x, 101., w, 327.), 17, PAPER);
        txt(&p, left, 136., "Буква диска", 17., true, INK);
        let enabled = !self.mounting;
        ui.scope_builder(
            UiBuilder::new().max_rect(box_at(x + w - 125., 118., 102., 37.)),
            |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.spacing_mut().interact_size.y = 34.;
                    ComboBox::from_id_salt("drive")
                        .width(97.)
                        .selected_text(&self.letter)
                        .show_ui(ui, |ui| {
                            for c in ('D'..='Z').rev() {
                                let l = format!("{c}:");
                                ui.selectable_value(&mut self.letter, l.clone(), l);
                            }
                        });
                });
            },
        );
        txt(&p, left, 187., "Расположение rclone.exe", 17., true, INK);
        if enabled {
            if let Some(path) =
                ui.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
            {
                self.exe = path.display().to_string()
            }
            input(
                ui,
                box_at(left, 210., w - 48., 44.),
                &mut self.exe,
                r"C:\Tools\rclone\rclone.exe",
                false,
            );
        } else {
            txt(
                &p,
                left,
                230.,
                "Отключите диск, чтобы изменить настройки.",
                15.,
                false,
                SUB,
            );
        }
        txt(
            &p,
            left,
            275.,
            "Перетащите официальный rclone.exe в окно или введите полный путь.",
            15.,
            false,
            SUB,
        );
        p.hline(left..=x + w - 24., 304., Stroke::new(1.0f32, LINE));
        txt(&p, left, 336., "Кэш записи", 17., true, INK);
        if button(
            ui,
            box_at(x + w - 149., 317., 123., 37.),
            if self.cache {
                "Включён"
            } else {
                "Выключен"
            },
            self.cache,
            enabled,
        ) {
            self.cache = !self.cache
        }
        txt(
            &p,
            left,
            373.,
            "До 2 ГБ. На компьютере могут остаться незашифрованные данные.",
            15.,
            false,
            SUB,
        );
        txt(
            &p,
            left,
            402.,
            "Изменения действуют до закрытия приложения.",
            14.,
            false,
            SUB,
        );
        for (i, title, url) in [
            (0, "Скачать rclone", "https://rclone.org/downloads/"),
            (1, "Скачать WinFsp", "https://winfsp.dev/"),
        ] {
            if button(
                ui,
                box_at(x + i as f32 * 166., 446., 153., 41.),
                title,
                false,
                true,
            ) {
                ui.ctx().open_url(OpenUrl::new_tab(url))
            }
        }
        if button(
            ui,
            box_at(x + w - 205., 446., 205., 41.),
            if self.online {
                "Подключить диск"
            } else {
                "Войти в Telegram"
            },
            true,
            !self.mounting && !self.working,
        ) {
            self.mount(None)
        }
        if self.online
            && button(
                ui,
                box_at(x, 505., 245., 40.),
                "Выйти из Telegram",
                false,
                !self.working && !self.mounting,
            )
        {
            self.logout = true
        }
    }
    fn content(&mut self, ui: &mut Ui, x: f32, w: f32, h: f32) {
        let p = ui.painter().clone();
        let title = match self.view {
            Disk => "Мой диск",
            History => "История снимков",
            Sync => "Синхронизация",
            About => "О программе",
            Settings => "Настройки",
            _ => "",
        };
        txt(&p, x, 55., title, 32., true, INK);
        if self.view == Settings {
            self.settings(ui, x, w)
        } else if self.view == About {
            card(&p, box_at(x, 103., w, 398.), 18, PAPER);
            plane(&p, pos2(x + 56., 166.), 33., ORANGE);
            txt(&p, x + 110., 154., "Tele2Rusted", 29., true, INK);
            txt(
                &p,
                x + 110.,
                188.,
                "Версия 0.2.0   /   Windows x64   /   Rust",
                16.,
                false,
                SUB,
            );
            for (i, line) in [
                "Автор оригинальной программы Xerife TeleDisco — Xerife Tech.",
                "Англоязычная версия Tele2Drive — dimzfrantic.",
                "Независимый проект. Не связан с Telegram.",
                "Шифрование блоков и индекса — XChaCha20-Poly1305.",
                "Удалённые файлы сохраняются в старых снимках.",
                "Храните отдельные копии важных данных.",
            ]
            .iter()
            .enumerate()
            {
                txt(
                    &p,
                    x + 27.,
                    245. + i as f32 * 36.,
                    line,
                    16.,
                    false,
                    if i == 5 { RUST } else { SUB },
                );
            }
            if button(
                ui,
                box_at(x + 25., 441., 190., 40.),
                "Исходный проект",
                false,
                true,
            ) {
                ui.ctx().open_url(OpenUrl::new_tab(
                    "https://github.com/dimzfrantic/Tele2Drive",
                ))
            }
            if button(
                ui,
                box_at(x + 230., 441., 184., 40.),
                "Xerife Tech",
                false,
                true,
            ) {
                ui.ctx().open_url(OpenUrl::new_tab(
                    "https://github.com/XerifeTech-code/xerife-teledisco",
                ))
            }
        } else if !self.online {
            card(&p, box_at(x, 104., w, 204.), 18, PAPER);
            txt(&p, x + 25., 151., "Подключите Telegram", 23., true, INK);
            txt(
                &p,
                x + 25.,
                194.,
                "Для доступа к зашифрованным данным разблокируйте диск.",
                16.,
                false,
                SUB,
            );
            if button(
                ui,
                box_at(x + 25., 235., 210., 45.),
                "Войти в Telegram",
                true,
                true,
            ) {
                self.go(Auth)
            }
        } else if self.view == Sync {
            for (i, title, detail, action) in [
                (
                    0,
                    "Обновить индекс",
                    "Получить последнюю версию диска из канала.",
                    Action::Refresh,
                ),
                (
                    1,
                    "Проверить файлы",
                    "Скачать все блоки и проверить их целостность.",
                    Action::Verify,
                ),
            ] {
                let y = 107. + i as f32 * 132.;
                card(&p, box_at(x, y, w, 116.), 17, PAPER);
                glyph(&p, pos2(x + 36., y + 39.), if i == 0 { 2 } else { 6 }, RUST);
                txt(&p, x + 63., y + 38., title, 20., true, INK);
                txt(&p, x + 23., y + 81., detail, 16., false, SUB);
                if button(
                    ui,
                    box_at(x + w - 165., y + 21., 142., 42.),
                    if i == 0 {
                        "Обновить"
                    } else {
                        "Проверить"
                    },
                    i == 0,
                    !self.working && !self.mounting,
                ) {
                    self.send(
                        action,
                        if i == 0 {
                            "Обновление…"
                        } else {
                            "Проверка…"
                        },
                    )
                }
            }
            txt(
                &p,
                x,
                397.,
                "Изменения сохраняются в Telegram при записи.",
                16.,
                false,
                SUB,
            );
            txt(
                &p,
                x,
                430.,
                "Перед ручной проверкой или обновлением отключите диск.",
                16.,
                false,
                SUB,
            );
        } else {
            let hist = self.view == History;
            if hist {
                txt(
                    &p,
                    x,
                    106.,
                    "Выберите снимок, чтобы открыть его только для чтения.",
                    16.,
                    false,
                    SUB,
                );
                if button(
                    ui,
                    box_at(x + w - 137., 34., 137., 42.),
                    "Обновить",
                    false,
                    !self.working && !self.mounting,
                ) {
                    self.send(Action::History, "Загрузка истории…")
                }
            } else {
                input(
                    ui,
                    box_at(x, 92., w - 201., 43.),
                    &mut self.query,
                    "Найти файл или папку",
                    false,
                );
                if button(
                    ui,
                    box_at(x + w - 188., 92., 188., 43.),
                    if self.mounted {
                        "Открыть диск"
                    } else {
                        "Подключить диск"
                    },
                    true,
                    !self.working,
                ) {
                    if self.mounted {
                        self.open()
                    } else {
                        self.mount(None)
                    }
                }
            }
            card(&p, box_at(x, 153., w, h - 233.), 16, PAPER);
            let mut selected = None;
            ui.scope_builder(
                UiBuilder::new().max_rect(box_at(x + 14., 165., w - 28., h - 256.)),
                |ui| {
                    ScrollArea::vertical().id_salt("rows").show(ui, |ui| {
                        if hist {
                            for (id, date) in &self.history {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("№ {id}     {date}"))
                                            .font(font(16., false)),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                !self.working && !self.mounting,
                                                Button::new("Открыть").min_size(vec2(119., 35.)),
                                            )
                                            .clicked()
                                        {
                                            selected = Some(*id)
                                        }
                                    });
                                });
                                ui.separator();
                            }
                            if self.history.is_empty() {
                                ui.label(if self.mounting {
                                    "Сначала отключите диск."
                                } else {
                                    "Нет загруженных снимков."
                                });
                            }
                        } else {
                            let q = self.query.to_lowercase();
                            let mut count = 0;
                            for (name, n) in &self.files {
                                if !name.to_lowercase().contains(&q) {
                                    continue;
                                }
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [100., 32.],
                                        Label::new(
                                            RichText::new(n.map_or_else(|| "Папка".into(), size))
                                                .color(SUB),
                                        ),
                                    );
                                    ui.add(
                                        Label::new(RichText::new(name).font(font(16., false)))
                                            .truncate(),
                                    )
                                    .on_hover_text(name);
                                });
                                ui.separator();
                                count += 1;
                            }
                            if count == 0 {
                                ui.label(if q.is_empty() {
                                    "Диск пуст. Добавьте файлы через Проводник."
                                } else {
                                    "Совпадений нет."
                                });
                            }
                        }
                    });
                },
            );
            if let Some(id) = selected {
                self.mount(Some(id))
            }
        }
        if !self.status.is_empty() {
            txt(
                &p,
                x,
                h - 38.,
                &self.status,
                15.,
                false,
                if self.error { RUST } else { SUB },
            );
        }
    }
}
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll();
        ctx.request_repaint_after(Duration::from_millis(220));
        if ctx.input(|i| i.viewport().close_requested()) && self.mounting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.confirm = true;
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(MILK))
            .show(ctx, |ui| {
                let width = ui.max_rect().width();
                let h = ui.max_rect().height();
                let side = if width < 1000. { 212. } else { 232. };
                let x = side + 24.;
                let w = width - x - 24.;
                if self.confirm || self.logout {
                    ui.disable()
                }
                self.sidebar(ui, side, h);
                match self.view {
                    Home => self.home(ui, x, w, h),
                    Auth => self.auth(ui, x, w, h),
                    _ => self.content(ui, x, w, h),
                }
            });
        if self.confirm || self.logout {
            let logout = self.logout;
            Modal::new(Id::new("confirmation")).show(ctx,|ui|{
 ui.set_width(390.);ui.heading(if logout{"Завершить сеанс Telegram?"}else{"Отключить диск?"});
 ui.add_space(12.);
 ui.label(if logout{"Будет отозван только сеанс Tele2Rusted на этом компьютере. Файлы останутся в канале."}else{"Закройте файлы и дождитесь завершения загрузок. Несохранённые изменения могут потеряться, особенно при включённом кэше."});
 ui.add_space(16.);
 ui.horizontal(|ui|{
 if ui.add_sized([170.,39.],Button::new("Отмена")).clicked(){self.confirm=false;self.logout=false}
 if ui.add_sized([190.,39.],Button::new(if logout{"Выйти"}else{"Отключить"}).fill(ORANGE)).clicked(){
 self.confirm=false;self.logout=false;
 if logout{self.send(Action::Logout,"Выход из Telegram…")}else{self.send(Action::Stop,"Отключение диска…")}
 }
 });
 });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_form() {
        let mut f = Form::default();
        assert!(f.validate(true).is_err());
        f.pass = "test passphrase".into();
        assert!(f.validate(true).is_ok());
        assert!(f.validate(false).is_err());
        f.again = f.pass.clone();
        f.api = "1".into();
        f.hash = "a".repeat(32);
        assert!(f.validate(false).is_ok());
        f.phone_mode = true;
        assert!(f.validate(false).is_err());
        f.phone = "+12345678901".into();
        assert!(f.validate(false).is_ok());
        f.clear();
        assert!(f.hash.is_empty() && f.phone.is_empty() && f.pass.is_empty());
    }
    #[test]
    fn render_views() {
        let ctx = Context::default();
        install(&ctx);
        let mut app = Desktop::new();
        for view in [Home, Disk, Sync, History, Settings, About, Auth] {
            app.view = view;
            app.online = view != Auth;
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(box_at(0., 0., 910., 620.)),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        app.sidebar(ui, 212., 620.);
                        match view {
                            Home => app.home(ui, 236., 650., 620.),
                            Auth => app.auth(ui, 236., 650., 620.),
                            _ => app.content(ui, 236., 650., 620.),
                        }
                    });
                },
            );
            assert!(out.shapes.len() > 12)
        }
    }
}

#[cfg(test)]
mod events {
    use super::*;
    #[test]
    fn auth_flow_without_network() {
        let mut app = Desktop::new();
        app.view = Auth;
        let (tx, rx) = mpsc::unbounded_channel();
        app.rx = Some(rx);
        tx.send(Notice::Qr(1, vec![true])).unwrap();
        app.poll();
        assert!(app.qr.is_some());
        for step in [Step::Code, Step::Password, Step::Create] {
            let (reply, _) = oneshot::channel();
            tx.send(Notice::Ask(step, reply)).unwrap();
            app.poll();
            assert!(app.qr.is_none());
            assert!(app.prompt.as_ref().unwrap().0 == step);
        }
        tx.send(Notice::Ready(vec![("a".into(), Some(7))], 2))
            .unwrap();
        app.poll();
        assert!(app.online && app.view == Home && app.prompt.is_none());
        tx.send(Notice::Closed).unwrap();
        app.poll();
        assert!(!app.online && app.files.is_empty() && app.history.is_empty());
    }
}
