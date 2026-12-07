#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod bootstrap;
mod config;
mod hardware;
mod jobs;
mod theme;
mod updater;

use config::Mode;
use eframe::egui::{self, Color32, Label, RichText};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use theme::{L, S, XL};

const PAGES: [&str; 4] = ["Главная", "Настройки", "Обновления", "Журнал"];
/// Status key, tile name and the state shown when the component is not ready.
const TILES: [(&str, &str, &str); 4] = [
    ("qwen", "Qwen Code", "Не установлен"),
    ("lmstudio", "LM Studio", "Не установлена"),
    ("gateway", "Гейтвей", "Не запущен"),
    ("model", "Модель", "Не скачана"),
];
const MODEL_DOWNLOAD: &str = "Загрузка модели";
const SESSIONS_PER_PAGE: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum WizardStep {
    Mode,
    Access,
    Workspace,
    Install,
    Ready,
}
const STEPS: [(WizardStep, &str); 5] = [
    (WizardStep::Mode, "Режим"),
    (WizardStep::Access, "Доступ"),
    (WizardStep::Workspace, "Папка"),
    (WizardStep::Install, "Установка"),
    (WizardStep::Ready, "Готово"),
];

struct App {
    settings: config::Settings,
    secrets: config::Secrets,
    project: String,
    page: usize,
    busy: bool,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<jobs::Event>,
    rx: mpsc::Receiver<jobs::Event>,
    progress: (String, f32),
    status: serde_json::Value,
    logs: Vec<String>,
    /// Message and the job that failed, if retrying makes sense.
    error: Option<(String, Option<jobs::Action>)>,
    update: Option<updater::Update>,
    update_message: String,
    next_update: Instant,
    wizard: Option<WizardStep>,
    active_action: Option<jobs::Action>,
    /// Started on the next frame; handlers queue jobs here instead of spawning them.
    pending: Option<jobs::Action>,
    mode_note: bool,
    update_tx: mpsc::Sender<jobs::Event>,
    update_rx: mpsc::Receiver<jobs::Event>,
    update_checking: bool,
    update_prompt: bool,
    postponed_update: Option<String>,
    sessions: Sessions,
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        // nvidia-smi may take a second; the model picker shows a placeholder until it returns.
        std::thread::spawn(hardware::detect);
        let (settings, secrets) = config::load();
        let mut app = Self::from_settings(settings, secrets);
        if app.wizard.is_none() {
            app.refresh_status();
        }
        app
    }
    fn from_settings(settings: config::Settings, mut secrets: config::Secrets) -> Self {
        let ready = settings.setup_completed && config::has_required_key(&settings, &mut secrets);
        let (tx, rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        Self {
            wizard: (!ready).then_some(WizardStep::Mode),
            active_action: None,
            pending: None,
            mode_note: false,
            update_tx,
            update_rx,
            update_checking: false,
            update_prompt: false,
            postponed_update: None,
            sessions: Sessions::new(),
            project: settings.workspace.clone(),
            page: 0,
            settings,
            secrets,
            busy: false,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
            progress: ("Готов к работе".into(), 0.),
            status: serde_json::json!({"local_editor": {"enabled": config::editor_enabled()}}),
            logs: vec![],
            error: None,
            update: None,
            update_message: "GitHub Releases · Supa-Doge/supa-dev".into(),
            next_update: Instant::now() + Duration::from_secs(15),
        }
    }
    /// Fills the status tiles, but never downloads the runtime unasked.
    fn refresh_status(&mut self) {
        if bootstrap::python().is_file() {
            self.pending = Some(jobs::Action::Inspect);
        }
    }
    fn redact(&self, mut text: String) -> String {
        // Neither credentials nor HTTP request bodies belong in the UI.
        for secret in self.secrets.all() {
            if !secret.is_empty() {
                text = text.replace(secret, "[ключ скрыт]");
            }
        }
        text
    }
    fn log(&mut self, value: String) {
        let clean = self.redact(value);
        self.logs.push(clean);
        if self.logs.len() > 1000 {
            self.logs.drain(..200);
        }
    }
    fn fail(&mut self, message: impl Into<String>) {
        self.error = Some((message.into(), None));
    }
    fn start(&mut self, action: jobs::Action) {
        if self.busy {
            return;
        }
        if matches!(
            action,
            jobs::Action::Configure | jobs::Action::Launch(_) | jobs::Action::Resume(..)
        ) {
            self.mode_note = false;
        }
        self.error = None;
        self.busy = true;
        self.progress = ("Выполняется…".into(), 0.);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.active_action = Some(action.clone());
        jobs::start(
            action,
            self.settings.clone(),
            self.secrets.clone(),
            self.tx.clone(),
            self.cancel.clone(),
        );
    }
    fn save(&mut self) {
        match config::save(&self.settings, &self.secrets) {
            Ok(()) => {
                self.log("Настройки сохранены на этом компьютере.".into());
                self.progress.0 = "Настройки сохранены".into();
            }
            Err(e) => self.fail(e.to_string()),
        }
    }
    /// Persists the mode at once; Qwen is reconfigured now or, while a job runs, at the next launch.
    fn set_mode(&mut self, mode: Mode) {
        let previous = std::mem::replace(&mut self.settings.mode, mode);
        if previous == mode {
            return;
        }
        if let Err(error) = config::save(&self.settings, &self.secrets) {
            self.settings.mode = previous;
            self.fail(error.to_string());
        } else if self.busy {
            self.mode_note = true;
        } else {
            self.pending = Some(jobs::Action::Configure);
        }
    }
    fn set_provider(&mut self, id: &str) {
        if self.settings.provider != id {
            self.settings.provider = id.into();
            self.settings.cloud_model = config::providers()[id]["defaultModel"]
                .as_str()
                .unwrap_or_default()
                .into();
        }
    }
    fn local_model(&self) -> serde_json::Value {
        config::local_models()["models"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|model| model["id"] == self.settings.local_model.as_str())
            .cloned()
            .unwrap_or_default()
    }
    /// Dot color, state and detail lines of a main-screen status tile.
    fn tile(&self, key: &str, not_ready: &str) -> (Color32, String, Vec<String>) {
        let item = &self.status[key];
        if self.settings.mode == Mode::Cloud && matches!(key, "lmstudio" | "model") {
            return (theme::TEXT_MUTED, "Не нужна в этом режиме".into(), vec![]);
        }
        if key != "model" {
            let (color, state) = match item["ready"].as_bool() {
                Some(true) => (theme::ACCENT, "Готово"),
                Some(false) => (theme::WARNING, not_ready),
                None => (theme::TEXT_MUTED, "Не проверено"),
            };
            let detail = item["detail"].as_str().map(String::from);
            return (color, state.into(), detail.into_iter().collect());
        }
        let (color, state) = if self.busy && self.progress.0.starts_with(MODEL_DOWNLOAD) {
            let percent = self.progress.1 * 100.;
            (theme::ACCENT, format!("Скачивается {percent:.0} %"))
        } else {
            let (color, state) = match item["state"].as_str() {
                Some("loaded") => (theme::ACCENT, "Загружена"),
                Some("downloaded") => (theme::ACCENT, "Скачана, выгружена"),
                Some("missing") => (theme::WARNING, not_ready),
                Some("unavailable") => (theme::DANGER, "Недоступна: SHA-256 не закреплён"),
                _ => (theme::TEXT_MUTED, "Не проверено"),
            };
            (color, state.to_string())
        };
        let local = self.local_model();
        let title = item["title"].as_str().or(local["title"].as_str());
        let mut lines = vec![title.unwrap_or(&self.settings.local_model).to_string()];
        if let (Some(cpu), Some(total @ 1..)) = (
            item["cpuExpertLayers"].as_u64(),
            item["expertLayers"].as_u64(),
        ) {
            lines.push(format!("Эксперты MoE на CPU: {cpu} из {total}"));
        }
        (color, state, lines)
    }
    /// Where Qwen's requests go in the current mode.
    fn route_hint(&self) -> String {
        let local = self.local_model();
        let local = local["title"]
            .as_str()
            .unwrap_or(&self.settings.local_model);
        let providers = config::providers();
        let provider = providers[self.settings.provider.as_str()]["title"]
            .as_str()
            .unwrap_or(&self.settings.provider);
        let model = match self.settings.cloud_model.as_str() {
            "" => "не указана",
            model => model,
        };
        match self.settings.mode {
            Mode::Local => format!(
                "Запросы обрабатывает локальная модель {local}, контекст {} тыс. токенов.",
                self.settings.local_context / 1024
            ),
            Mode::Cloud => format!("Запросы идут к провайдеру {provider}, модель {model}."),
            Mode::Gateway => format!(
                "Запросы идут к провайдеру {provider}, модель {model}. Отклонённые промпты правит {local}."
            ),
        }
    }
    /// Large segmented switch; returns the mode the user clicked.
    fn mode_switch(ui: &mut egui::Ui, current: Mode) -> Option<Mode> {
        let mut chosen = None;
        ui.columns(Mode::ALL.len(), |columns| {
            for (ui, mode) in columns.iter_mut().zip(Mode::ALL) {
                let text = match mode {
                    Mode::Gateway => "Облако и локальная правка отклонённых промптов",
                    Mode::Cloud => "Без локальной правки; ключи остаются в гейтвее",
                    Mode::Local => "Все задачи выполняет локальная модель",
                };
                if theme::segment(ui, current == mode, mode.title(), text).clicked() {
                    chosen = Some(mode);
                }
            }
        });
        chosen
    }
    fn tiles(&self, ui: &mut egui::Ui) {
        let per_row = if ui.available_width() >= theme::TILE_ROW_WIDTH {
            4
        } else {
            2
        };
        for row in TILES.chunks(per_row) {
            ui.columns(per_row, |columns| {
                for (ui, (key, name, not_ready)) in columns.iter_mut().zip(row) {
                    let (color, state, lines) = self.tile(key, not_ready);
                    theme::card(ui, |ui| {
                        ui.set_min_height(theme::TILE_HEIGHT);
                        ui.horizontal(|ui| {
                            theme::dot(ui, color);
                            ui.add(Label::new(RichText::new(*name).strong()).truncate());
                        });
                        ui.add(Label::new(RichText::new(state).color(color)).truncate());
                        for line in lines {
                            ui.add(Label::new(theme::caption(line)).truncate());
                        }
                    });
                }
            });
        }
    }
    fn home(&mut self, ui: &mut egui::Ui) {
        theme::header(ui, "Главная", "");
        let installed = self.status["qwen"]["ready"].as_bool() == Some(true);
        let installing = self.busy && self.active_action == Some(jobs::Action::Install);
        if installed || installing {
            ui.label("Папка проекта");
            let (field, launch) = egui::Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.add(
                        theme::input(&mut self.project)
                            .desired_width(f32::INFINITY)
                            .hint_text("Путь к папке проекта"),
                    )
                },
                |ui| {
                    ui.add_enabled(!self.busy, theme::primary("Запустить Qwen в терминале"))
                        .clicked()
                },
            );
            if launch {
                self.start(jobs::Action::Launch(self.project.clone()));
            }
            // Fetch once the path is no longer being typed, so each keystroke does not run Qwen.
            if installed
                && !field.has_focus()
                && self.sessions.project.as_deref() != Some(&self.project)
            {
                self.sessions
                    .fetch(&self.project, &self.settings, &self.secrets);
            }
            if installed {
                if let Some((folder, id)) = self.sessions.ui(
                    ui,
                    !self.busy,
                    (&self.project, &self.settings, &self.secrets),
                ) {
                    self.start(jobs::Action::Resume(folder, id));
                }
            }
        } else if self.busy {
            theme::loading(ui, &self.progress.0);
        } else if theme::empty_state(
            ui,
            "Окружение не установлено",
            "Установите Qwen Code и компоненты выбранного режима. Уже установленное используется повторно.",
            Some("Установить окружение"),
        ) {
            self.start(jobs::Action::Install);
        }

        theme::section(ui, "Режим работы");
        if let Some(mode) = Self::mode_switch(ui, self.settings.mode) {
            self.set_mode(mode);
        }
        ui.label(self.route_hint());
        if !config::has_required_key(&self.settings, &mut self.secrets) {
            theme::callout(
                ui,
                "Для этого режима нужен ключ облачного провайдера. Добавьте его в настройках.",
                theme::WARNING,
                theme::WARNING_DIM,
            );
            if ui.button("Открыть настройки").clicked() {
                self.page = 1;
            }
        }
        ui.label(theme::caption(if self.mode_note {
            "Идёт другая операция, поэтому новый режим применится при следующем запуске Qwen. Открытые терминалы остаются в прежнем режиме."
        } else {
            "Уже открытые терминалы остаются в прежнем режиме."
        }));

        theme::section(ui, "Состояние");
        self.tiles(ui);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.busy, egui::Button::new("Проверить состояние"))
                .clicked()
            {
                self.start(jobs::Action::Inspect);
            }
            if ui
                .add_enabled(!self.busy, egui::Button::new("Установить / восстановить"))
                .clicked()
            {
                self.start(jobs::Action::Install);
            }
        });

        if self.settings.mode == Mode::Cloud {
            return;
        }
        let editor = self.settings.mode == Mode::Gateway;
        theme::section(
            ui,
            if editor {
                "Локальный редактор"
            } else {
                "Локальная модель"
            },
        );
        ui.label(theme::caption(if editor {
            "Модель загружается только для правки отклонённого промпта и выгружается после неё; при простое через 60 секунд."
        } else {
            "Модель загружается при старте сессии Qwen и остаётся в памяти до её завершения."
        }));
        let enabled = self.status["local_editor"]["enabled"]
            .as_bool()
            .unwrap_or(true);
        ui.horizontal(|ui| {
            let stop = if editor {
                "Остановить и выгрузить редактор"
            } else {
                "Остановить и выгрузить модель"
            };
            if ui
                .add_enabled(!self.busy, egui::Button::new(stop))
                .clicked()
            {
                self.start(jobs::Action::StopLocal);
            }
            let resume = if editor {
                "Включить редактор"
            } else {
                "Включить модель"
            };
            if !enabled
                && ui
                    .add_enabled(!self.busy, egui::Button::new(resume))
                    .clicked()
            {
                self.start(jobs::Action::ResumeLocal);
            }
        });
        if !enabled {
            ui.label(theme::caption(if editor {
                "Редактор остановлен. Облачный Qwen работает; правка отклонённых промптов возобновится после включения."
            } else {
                "Модель остановлена и не загрузится, пока вы её не включите."
            }));
        }
    }
    fn provider_ui(&mut self, ui: &mut egui::Ui) {
        let providers = config::providers();
        let mut presets: Vec<_> = providers.as_object().into_iter().flatten().collect();
        presets.sort_by(|a, b| a.1["title"].as_str().cmp(&b.1["title"].as_str()));
        let width = theme::field_width(ui);
        let mut chosen = None;
        egui::ComboBox::from_id_salt("provider")
            .width(width)
            .selected_text(
                providers[self.settings.provider.as_str()]["title"]
                    .as_str()
                    .unwrap_or_default(),
            )
            .show_ui(ui, |ui| {
                for (id, preset) in &presets {
                    let title = preset["title"].as_str().unwrap_or(id);
                    if ui
                        .selectable_label(self.settings.provider == **id, title)
                        .clicked()
                    {
                        chosen = Some(id.to_string());
                    }
                }
            });
        if let Some(id) = chosen {
            self.set_provider(&id);
        }
        let preset = &providers[self.settings.provider.as_str()];
        let text = |key: &str| preset[key].as_str().unwrap_or_default();
        // Kitani sends project code to third-party nodes; that must not read as fine print.
        if self.settings.provider == "kitani" {
            theme::callout(ui, text("hint"), theme::WARNING, theme::WARNING_DIM);
        } else {
            ui.label(theme::caption(text("hint")));
        }
        ui.label("Модель");
        if self.settings.provider == "custom" {
            ui.add(
                theme::input(&mut self.settings.cloud_model)
                    .desired_width(width)
                    .hint_text("Идентификатор модели на сервере"),
            );
            ui.label("Адрес сервера");
            ui.add(
                theme::input(&mut self.settings.custom_base_url)
                    .desired_width(width)
                    .hint_text("https://example.com/v1"),
            );
            if !self.settings.custom_base_url.trim().is_empty()
                && let Err(error) = config::validate_custom_url(&self.settings.custom_base_url)
            {
                ui.label(
                    RichText::new(error.to_string())
                        .size(theme::CAPTION)
                        .color(theme::DANGER),
                );
            }
        } else {
            egui::ComboBox::from_id_salt("cloud_model")
                .width(width)
                .selected_text(self.settings.cloud_model.as_str())
                .show_ui(ui, |ui| {
                    let models = preset["models"].as_array().into_iter().flatten();
                    for model in models.filter_map(|model| model.as_str()) {
                        ui.selectable_value(&mut self.settings.cloud_model, model.into(), model);
                    }
                });
        }
        ui.label(text("keyLabel"));
        ui.add(
            theme::input(self.secrets.get_mut(text("secret")))
                .password(true)
                .desired_width(width)
                .hint_text("Вставьте ключ"),
        );
        if self.settings.provider == "qwencloud"
            && ui
                .small_button("Подхватить ключ из установленного Qwen")
                .clicked()
        {
            match config::import_qwen_key() {
                Some(key) => {
                    self.secrets.qwen = key;
                    self.error = None;
                    self.log("Ключ импортирован. Сохраните настройки.".into());
                }
                None => self.fail("Сохранённый ключ Qwen не найден."),
            }
        }
        ui.label(theme::caption(if cfg!(windows) {
            "Ключ хранится только на этом компьютере и зашифрован средствами Windows для вашего пользователя."
        } else {
            "Ключ хранится только на этом компьютере: каталог 0700, файл 0600."
        }));
    }
    fn local_model_ui(&mut self, ui: &mut egui::Ui, with_context: bool) {
        let width = theme::field_width(ui);
        let model = self.local_model();
        let registry = config::local_models();
        let context = if self.settings.mode == Mode::Local {
            self.settings.local_context as f64
        } else {
            registry["editorContextLength"].as_f64().unwrap_or(16384.)
        };
        let advice =
            hardware::detected().map(|hw| (hw, hardware::recommend(&registry, hw, context)));
        let recommended = advice.as_ref().and_then(|(_, (id, _))| id.clone());
        egui::ComboBox::from_id_salt("local_model")
            .width(width)
            .truncate()
            .selected_text(
                model["title"]
                    .as_str()
                    .unwrap_or(&self.settings.local_model),
            )
            .show_ui(ui, |ui| {
                ui.set_max_width(width);
                for (id, mut label, note, pinned) in local_choices() {
                    if recommended.as_deref() == Some(id.as_str()) {
                        label.push_str(" · рекомендуется");
                    }
                    let item = egui::Button::selectable(self.settings.local_model == id, label);
                    if ui.add_enabled(pinned, item).clicked() {
                        self.settings.local_model = id;
                    }
                    ui.label(theme::caption(note));
                }
            });
        ui.label(theme::caption(model["note"].as_str().unwrap_or_default()));
        match &advice {
            None => {
                ui.label(theme::caption("Определяем видеокарту и память…"));
            }
            Some((hw, (id, reason))) => {
                let title = |id: &str| {
                    registry["models"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|m| m["id"] == id)
                        .and_then(|m| m["title"].as_str())
                        .unwrap_or(id)
                        .to_string()
                };
                let advice = match id {
                    Some(id) => format!(
                        "{}. Рекомендуется {}: {reason}.",
                        hardware::summary(hw),
                        title(id)
                    ),
                    None => format!("{}: {reason}.", hardware::summary(hw)),
                };
                ui.label(theme::caption(advice));
                let available = hw.gpu.as_ref().map_or(0., |gpu| gpu.1) + hw.ram;
                if hardware::need(&registry, &model, context) > available {
                    ui.colored_label(
                        theme::WARNING,
                        "Выбранная модель не поместится в память этого компьютера.",
                    );
                }
            }
        }
        if let Some(size) = model["sizeBytes"].as_f64() {
            ui.label(theme::caption(disk_text(size)));
        }
        if with_context {
            ui.horizontal(|ui| {
                ui.label("Контекст");
                for context in config::LOCAL_CONTEXTS {
                    let label = format!("{} тыс. токенов", context / 1024);
                    ui.selectable_value(&mut self.settings.local_context, context, label);
                }
            });
        }
        if model["gated"].as_bool() == Some(true) {
            ui.label("Токен Hugging Face");
            ui.add(
                theme::input(&mut self.secrets.hf)
                    .password(true)
                    .desired_width(width)
                    .hint_text("hf_…"),
            );
            ui.label(theme::caption(
                "Модель в закрытом репозитории: примите её условия на huggingface.co и создайте токен с правом чтения.",
            ));
        }
    }
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        theme::header(ui, "Настройки", "");
        theme::section(ui, "Режим работы");
        if let Some(mode) = Self::mode_switch(ui, self.settings.mode) {
            self.set_mode(mode);
        }
        theme::section(ui, "Облачный провайдер");
        if self.settings.mode == Mode::Local {
            ui.label(theme::caption(
                "В режиме «Локально» облачный провайдер не используется.",
            ));
        }
        self.provider_ui(ui);
        theme::section(ui, "Локальная модель");
        if self.settings.mode == Mode::Cloud {
            ui.label(theme::caption(
                "В режиме «Облако напрямую» локальная модель не используется.",
            ));
        }
        self.local_model_ui(ui, true);
        theme::section(ui, "Рабочая папка");
        ui.label(theme::caption(
            "Папка для проектов, временных файлов и кэша.",
        ));
        let width = theme::field_width(ui);
        ui.add(theme::input(&mut self.settings.workspace).desired_width(width));
        theme::section(ui, "Запуск");
        ui.horizontal(|ui| {
            ui.label("Порт гейтвея");
            ui.add(egui::DragValue::new(&mut self.settings.gateway_port).range(1025..=65535));
        });
        ui.checkbox(
            &mut self.settings.yolo,
            "Запускать с --approval-mode=yolo (как в командной инструкции)",
        );
        ui.add_space(L);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.busy, theme::primary("Сохранить"))
                .clicked()
            {
                self.save();
            }
            if ui
                .add_enabled(!self.busy, egui::Button::new("Применить к Qwen"))
                .clicked()
            {
                self.start(jobs::Action::Configure);
            }
        });
        ui.label(theme::caption(format!(
            "Данные приложения: {}",
            config::home().display()
        )));
    }
    fn updates(&mut self, ui: &mut egui::Ui) {
        theme::header(
            ui,
            "Обновления",
            &format!("Установлена версия {}", env!("CARGO_PKG_VERSION")),
        );
        ui.hyperlink_to(
            "Supa-Doge/supa-dev на GitHub Releases",
            "https://github.com/Supa-Doge/supa-dev/releases",
        );
        ui.label(&self.update_message);
        if ui
            .add_enabled(
                !self.update_checking,
                egui::Button::new("Проверить и скачать обновление"),
            )
            .clicked()
        {
            self.check_updates();
        }
        if let Some(update) = &self.update {
            ui.label(
                RichText::new(format!("Доступна версия {}", update.version)).color(theme::ACCENT),
            );
            if update.path.is_some()
                && ui
                    .add_enabled(!self.busy, theme::primary("Обновиться"))
                    .clicked()
            {
                self.update_prompt = true;
            }
        }
    }
    fn log_page(&self, ui: &mut egui::Ui) {
        theme::header(ui, "Журнал", "Ключи и тела запросов сюда не попадают.");
        if self.logs.is_empty() {
            theme::empty_state(
                ui,
                "Журнал пуст",
                "Здесь появятся сообщения установки, проверки и запуска.",
                None,
            );
            return;
        }
        if ui.button("Скопировать журнал").clicked() {
            ui.ctx().copy_text(self.logs.join("\n"));
        }
        theme::card(ui, |ui| {
            for line in &self.logs {
                ui.label(RichText::new(line).monospace());
            }
        });
    }
    fn error_ui(&mut self, ui: &mut egui::Ui) {
        let Some((text, retry)) = self.error.clone() else {
            return;
        };
        let title = match &retry {
            Some(jobs::Action::Install) => "Установка не завершена",
            Some(jobs::Action::Inspect) => "Не удалось проверить состояние",
            Some(jobs::Action::Configure) => "Настройки не применены к Qwen",
            Some(jobs::Action::StopLocal) => "Модель не выгружена",
            Some(jobs::Action::ResumeLocal) => "Локальная модель не включена",
            Some(jobs::Action::Launch(_) | jobs::Action::Resume(..)) => "Qwen не запущен",
            _ => "Действие не выполнено",
        };
        let mut actions = vec![];
        if retry.is_some() && !self.busy {
            actions.push("Повторить");
        }
        if retry.is_some() && self.wizard.is_none() {
            actions.push("Журнал");
        }
        actions.push("Закрыть");
        match theme::error_card(ui, title, &text, &actions).map(|index| actions[index]) {
            Some("Повторить") => {
                if let Some(action) = retry {
                    self.start(action);
                }
            }
            Some("Журнал") => self.page = 3,
            Some(_) => self.error = None,
            None => {}
        }
    }
    fn finish_setup(&mut self) {
        self.settings.setup_completed = true;
        match config::save(&self.settings, &self.secrets) {
            Ok(()) => {
                self.wizard = None;
                self.page = 0;
                self.error = None;
                self.next_update = Instant::now() + Duration::from_secs(2);
                self.refresh_status();
            }
            Err(error) => {
                self.settings.setup_completed = false;
                self.fail(error.to_string());
            }
        }
    }
    fn can_continue(&mut self) -> bool {
        match self.wizard {
            Some(WizardStep::Access) => config::has_required_key(&self.settings, &mut self.secrets),
            Some(WizardStep::Workspace) => !self.settings.workspace.trim().is_empty(),
            _ => true,
        }
    }
    fn advance_wizard(&mut self) {
        let next = match self.wizard {
            Some(WizardStep::Mode) => WizardStep::Access,
            Some(WizardStep::Access) => {
                let key = self
                    .secrets
                    .get_mut(&config::provider_secret(&self.settings.provider));
                *key = key.trim().to_string();
                if !self.can_continue() {
                    self.fail("Введите ключ провайдера, чтобы продолжить.");
                    return;
                }
                WizardStep::Workspace
            }
            Some(WizardStep::Workspace) => {
                if !self.can_continue() {
                    self.fail("Укажите рабочую папку.");
                    return;
                }
                self.project = self.settings.workspace.clone();
                WizardStep::Install
            }
            _ => return,
        };
        match config::save(&self.settings, &self.secrets) {
            Ok(()) => {
                self.wizard = Some(next);
                self.error = None;
            }
            Err(error) => self.fail(error.to_string()),
        }
    }
    fn wizard_ui(&mut self, ui: &mut egui::Ui) {
        let Some(step) = self.wizard else {
            return;
        };
        let current = step as usize;
        theme::header(
            ui,
            "Добро пожаловать в Supa Dev",
            "Подготовим Qwen к работе за несколько шагов.",
        );
        ui.horizontal_wrapped(|ui| {
            for (index, (_, label)) in STEPS.iter().enumerate() {
                let (color, fill) = if index == current {
                    (theme::ACCENT, theme::ACCENT_DIM)
                } else if index < current {
                    (theme::TEXT, theme::SURFACE_RAISED)
                } else {
                    (theme::TEXT_MUTED, theme::SURFACE)
                };
                theme::pill(ui, &format!("{}. {label}", index + 1), color, fill);
            }
        });
        let mode = self.settings.mode;
        match step {
            WizardStep::Mode => {
                theme::section(ui, "Как будет работать Qwen?");
                if let Some(mode) = Self::mode_switch(ui, mode) {
                    self.settings.mode = mode;
                }
                ui.label(theme::caption(
                    "Режим можно сменить позже на главном экране.",
                ));
            }
            WizardStep::Access => {
                if mode.needs_cloud_key() {
                    theme::section(ui, "Облачный провайдер");
                    self.provider_ui(ui);
                }
                if mode.needs_local_model() {
                    theme::section(
                        ui,
                        if mode == Mode::Local {
                            "Локальная модель"
                        } else {
                            "Модель для правки промптов"
                        },
                    );
                    self.local_model_ui(ui, mode == Mode::Local);
                }
            }
            WizardStep::Workspace => {
                theme::section(ui, "Где будем работать?");
                ui.label(theme::caption(
                    "Папка для проектов, временных файлов и кэша. Для каждого запуска можно выбрать отдельную папку проекта.",
                ));
                let width = theme::field_width(ui);
                ui.add(theme::input(&mut self.settings.workspace).desired_width(width));
            }
            WizardStep::Install => self.install_step(ui),
            WizardStep::Ready => {
                theme::section(ui, "Всё готово к работе");
                ui.label("Выберите папку проекта и запустите Qwen кнопкой на главном экране.");
                ui.add_space(L);
                if ui.add(theme::primary("Начать работу")).clicked() {
                    self.finish_setup();
                }
            }
        }
    }
    fn install_step(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Установка окружения");
        let model = self.local_model();
        ui.label(if self.settings.mode.needs_local_model() {
            format!(
                "Установим Qwen Code, встроенный Python, гейтвей, LM Studio и модель {}.",
                model["title"]
                    .as_str()
                    .unwrap_or(&self.settings.local_model)
            )
        } else {
            "Установим Qwen Code, встроенный Python и гейтвей. LM Studio и локальная модель в этом режиме не нужны.".into()
        });
        if let Some(size) = model["sizeBytes"].as_f64()
            && self.settings.mode.needs_local_model()
        {
            ui.label(theme::caption(disk_text(size)));
        }
        ui.label(theme::caption(
            "Уже установленные компоненты используются повторно, прерванное скачивание продолжится.",
        ));
        ui.add_space(L);
        if self.busy {
            theme::loading(ui, &self.progress.0);
            ui.add(
                egui::ProgressBar::new(self.progress.1.clamp(0., 1.))
                    .fill(theme::ACCENT)
                    .animate(true),
            );
            if ui.button("Отменить установку").clicked() {
                self.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("Назад").clicked() {
                self.wizard = Some(WizardStep::Workspace);
                self.error = None;
            }
            if ui.add(theme::primary("Установить окружение")).clicked() {
                self.start(jobs::Action::Install);
            }
        });
        if ui
            .small_button("Установить позже и открыть приложение")
            .clicked()
        {
            self.finish_setup();
        }
    }
    /// Back/Continue for the form steps, pinned to the bottom so it never scrolls away.
    fn wizard_nav(&mut self, ui: &mut egui::Ui) {
        let Some(step) = self.wizard else {
            return;
        };
        let current = step as usize;
        let can_continue = self.can_continue();
        ui.horizontal(|ui| {
            if current > 0 && ui.button("Назад").clicked() {
                self.wizard = Some(STEPS[current - 1].0);
                self.error = None;
            }
            if ui
                .add_enabled(can_continue, theme::primary("Продолжить"))
                .clicked()
            {
                self.advance_wizard();
            }
        });
    }
    fn check_updates(&mut self) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_message = "Проверка обновлений…".into();
        self.next_update = Instant::now() + Duration::from_secs(6 * 3600);
        jobs::start(
            jobs::Action::CheckUpdate,
            self.settings.clone(),
            self.secrets.clone(),
            self.update_tx.clone(),
            Arc::new(AtomicBool::new(false)),
        );
    }
    fn update_event(&mut self, event: jobs::Event) {
        match event {
            jobs::Event::Update(value) => {
                self.update_prompt = value.path.is_some()
                    && self.postponed_update.as_deref() != Some(value.version.as_str());
                self.update_message = "Обновление скачано и готово к установке".into();
                self.update = Some(value);
            }
            jobs::Event::Progress(text, _) | jobs::Event::UpdateStatus(text) => {
                self.update_message = text
            }
            jobs::Event::Error(error) => {
                self.update_message = error.clone();
                self.log(error);
            }
            jobs::Event::Done(success) => {
                self.update_checking = false;
                if !success {
                    self.next_update = Instant::now() + Duration::from_secs(30 * 60);
                }
            }
            _ => {}
        }
    }
    fn postpone_update(&mut self) {
        self.update_prompt = false;
        self.postponed_update = self.update.as_ref().map(|u| u.version.clone());
    }
    fn operation_finished(&mut self, success: bool) {
        self.busy = false;
        if success {
            self.progress = ("Готово".into(), 1.);
            if matches!(self.active_action, Some(jobs::Action::Install))
                && self.wizard == Some(WizardStep::Install)
            {
                self.wizard = Some(WizardStep::Ready);
            }
        }
        self.active_action = None;
    }
    fn update_modal(&mut self, ctx: &egui::Context) {
        if !self.update_prompt || self.busy || self.wizard.is_some() {
            return;
        }
        let Some(update) = self.update.clone() else {
            return;
        };
        let Some(path) = update.path else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("update_confirmation"))
            .frame(
                egui::Frame::popup(&ctx.style())
                    .inner_margin(XL)
                    .corner_radius(theme::RADIUS),
            )
            .show(ctx, |ui| {
                ui.set_width(theme::MODAL_WIDTH);
                ui.label(
                    RichText::new("Найдено обновление. Обновиться?")
                        .size(theme::TITLE)
                        .strong(),
                );
                ui.label(format!(
                    "Версия {} уже скачана. Приложение перезапустится.",
                    update.version
                ));
                ui.add_space(S);
                ui.horizontal(|ui| {
                    if ui.add(theme::primary("Обновиться")).clicked() {
                        match updater::restart(&path) {
                            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => {
                                self.update_prompt = false;
                                self.fail(e.to_string());
                            }
                        }
                    }
                    if ui.button("Позже").clicked() {
                        self.postpone_update();
                    }
                });
            });
        if response.should_close() {
            self.postpone_update();
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                jobs::Event::Log(value) => self.log(value),
                jobs::Event::Progress(text, value) => {
                    // Byte counters would flood the log; the first model-download tick is enough.
                    let ticking = text.starts_with(MODEL_DOWNLOAD)
                        && self.progress.0.starts_with(MODEL_DOWNLOAD);
                    if self.progress.0 != text && !text.contains(" MB") && !ticking {
                        self.log(text.clone());
                    }
                    self.progress = (text, value);
                }
                jobs::Event::Status(value) => self.status = value,
                jobs::Event::Error(value) => {
                    let value = self.redact(value);
                    self.log(value.clone());
                    // The first error of a job is the specific one; the runner's summary follows it.
                    if self.error.is_none() {
                        self.error = Some((value, self.active_action.clone()));
                    }
                }
                jobs::Event::Done(success) => self.operation_finished(success),
                jobs::Event::Update(value) => {
                    self.update_message = "Обновление скачано и проверено по SHA-256".into();
                    self.update = Some(value);
                }
                jobs::Event::UpdateStatus(value) => self.update_message = value,
                jobs::Event::Sessions(_) => {}
            }
        }
        while let Ok(event) = self.sessions.rx.try_recv() {
            let event = match event {
                jobs::Event::Error(error) => jobs::Event::Error(self.redact(error)),
                event => event,
            };
            self.sessions.event(event);
        }
        if let Some(action) = self.pending.take() {
            self.start(action);
        }
        while let Ok(event) = self.update_rx.try_recv() {
            self.update_event(event);
        }
        if self.wizard.is_none() && !self.update_checking && Instant::now() >= self.next_update {
            self.check_updates();
        }
        egui::TopBottomPanel::bottom("progress")
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::vec2(XL, S)),
            )
            .show(ctx, |ui| {
                let busy = self.busy;
                let text = self.progress.0.clone();
                let update = self.update.is_some();
                let (_, (cancel, open_update)) = egui::Sides::new().shrink_left().truncate().show(
                    ui,
                    |ui| {
                        if busy {
                            ui.spinner();
                        }
                        ui.label(theme::caption(text));
                    },
                    |ui| {
                        let open = update
                            && theme::pill(
                                ui,
                                "Доступно обновление",
                                theme::ACCENT,
                                theme::ACCENT_DIM,
                            )
                            .interact(egui::Sense::click())
                            .clicked();
                        (busy && ui.small_button("Отменить").clicked(), open)
                    },
                );
                if cancel {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                if open_update {
                    self.page = 2;
                }
                if busy {
                    ui.add(
                        egui::ProgressBar::new(self.progress.1.clamp(0., 1.))
                            .fill(theme::ACCENT)
                            .animate(true),
                    );
                }
            });
        if self.wizard.is_some_and(|step| step < WizardStep::Install) {
            egui::TopBottomPanel::bottom("wizard_nav")
                .frame(
                    egui::Frame::new()
                        .fill(theme::BG)
                        .inner_margin(egui::vec2(XL, L)),
                )
                .show(ctx, |ui| {
                    theme::centered(ui, theme::NARROW_WIDTH, |ui| self.wizard_nav(ui))
                });
        }
        if self.wizard.is_none() {
            egui::SidePanel::left("nav")
                .exact_width(theme::SIDEBAR_WIDTH)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::SURFACE).inner_margin(L))
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("Supa Dev")
                            .size(theme::TITLE)
                            .strong()
                            .color(theme::ACCENT),
                    );
                    ui.label(theme::caption(format!(
                        "Версия {}",
                        env!("CARGO_PKG_VERSION")
                    )));
                    ui.add_space(XL);
                    for (index, label) in PAGES.iter().enumerate() {
                        let item = egui::Button::selectable(self.page == index, *label)
                            .min_size(egui::vec2(ui.available_width(), 0.));
                        if ui.add(item).clicked() {
                            self.page = index;
                        }
                    }
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(XL))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = if self.wizard.is_some() {
                            theme::NARROW_WIDTH
                        } else {
                            theme::MAX_WIDTH
                        };
                        theme::centered(ui, width, |ui| {
                            self.error_ui(ui);
                            if self.wizard.is_some() {
                                self.wizard_ui(ui);
                            } else {
                                match self.page {
                                    0 => self.home(ui),
                                    1 => self.settings_page(ui),
                                    2 => self.updates(ui),
                                    _ => self.log_page(ui),
                                }
                            }
                        });
                    });
            });
        self.update_modal(ctx);
        ctx.request_repaint_after(Duration::from_millis(
            if self.busy || self.update_checking {
                100
            } else {
                1000
            },
        ));
    }
}

fn gb(bytes: f64) -> String {
    format!("{:.1} ГБ", bytes / 1e9).replace('.', ",")
}
/// The «Последние сессии» list: Qwen Code's own session listing for the project, paged locally.
struct Sessions {
    items: Vec<serde_json::Value>,
    /// Project the list was (or is being) loaded for.
    project: Option<String>,
    loading: bool,
    error: Option<String>,
    page: usize,
    tx: mpsc::Sender<jobs::Event>,
    rx: mpsc::Receiver<jobs::Event>,
}
impl Sessions {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            items: vec![],
            project: None,
            loading: false,
            error: None,
            page: 0,
            tx,
            rx,
        }
    }
    fn fetch(&mut self, project: &str, settings: &config::Settings, secrets: &config::Secrets) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        self.project = Some(project.to_string());
        jobs::start(
            jobs::Action::Sessions(project.to_string()),
            settings.clone(),
            secrets.clone(),
            self.tx.clone(),
            Arc::new(AtomicBool::new(false)),
        );
    }
    fn event(&mut self, event: jobs::Event) {
        match event {
            jobs::Event::Sessions(items) => {
                self.items = items.as_array().cloned().unwrap_or_default();
                self.page = 0;
            }
            jobs::Event::Error(error) if self.error.is_none() => self.error = Some(error),
            jobs::Event::Done(_) => self.loading = false,
            _ => {}
        }
    }
    fn pages(&self) -> usize {
        self.items.len().div_ceil(SESSIONS_PER_PAGE).max(1)
    }
    /// Returns (folder, session id) when the user picks a session to continue.
    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        (project, settings, secrets): (&str, &config::Settings, &config::Secrets),
    ) -> Option<(String, String)> {
        let mut chosen = None;
        theme::section(ui, "Последние сессии");
        if let Some(error) = &self.error {
            ui.colored_label(theme::WARNING, error);
        } else if self.loading && self.items.is_empty() {
            theme::loading(ui, "Загружаем сессии Qwen…");
        } else if self.items.is_empty() {
            ui.label(theme::caption(
                "В этой папке ещё нет сессий Qwen. Они появятся после первого запуска.",
            ));
        }
        self.page = self.page.min(self.pages() - 1);
        if !self.items.is_empty() {
            theme::card(ui, |ui| {
                for item in self
                    .items
                    .iter()
                    .skip(self.page * SESSIONS_PER_PAGE)
                    .take(SESSIONS_PER_PAGE)
                {
                    let title = item["title"].as_str().unwrap_or_default();
                    egui::Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.add(Label::new(title).truncate()).on_hover_text(title);
                        },
                        |ui| {
                            if ui
                                .add_enabled(enabled, egui::Button::new("Продолжить"))
                                .clicked()
                            {
                                let folder = item["cwd"].as_str().unwrap_or(project);
                                let id = item["id"].as_str().unwrap_or_default();
                                chosen = Some((folder.to_string(), id.to_string()));
                            }
                            ui.label(theme::caption(item["when"].as_str().unwrap_or_default()));
                        },
                    );
                }
            });
        }
        ui.horizontal(|ui| {
            if self.pages() > 1 {
                if ui
                    .add_enabled(self.page > 0, egui::Button::new("Назад"))
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.label(format!("{} из {}", self.page + 1, self.pages()));
                if ui
                    .add_enabled(self.page + 1 < self.pages(), egui::Button::new("Далее"))
                    .clicked()
                {
                    self.page += 1;
                }
            }
            if ui
                .add_enabled(!self.loading, egui::Button::new("Обновить"))
                .clicked()
            {
                self.fetch(project, settings, secrets);
            }
            if self.loading {
                ui.spinner();
            }
        });
        chosen
    }
}
fn disk_text(bytes: f64) -> String {
    // shortcut: fixed 100 MB headroom over the file size; use the downloader's own figure if it ever reports one.
    format!(
        "Скачать {}; свободного места нужно около {}.",
        gb(bytes),
        gb(bytes + 1e8)
    )
}
/// Local-model picker entries: id, «title — size», note, and whether the download is pinned by SHA-256.
fn local_choices() -> Vec<(String, String, String, bool)> {
    let registry = config::local_models();
    let models = registry["models"].as_array().into_iter().flatten();
    models
        .map(|model| {
            let pinned = model["sha256"].is_string();
            let mut note = model["note"].as_str().unwrap_or_default().to_string();
            if !pinned {
                note.push_str(" Недоступна: SHA-256 ещё не закреплён.");
            }
            let size = gb(model["sizeBytes"].as_f64().unwrap_or_default());
            let title = model["title"].as_str().unwrap_or_default();
            let id = model["id"].as_str().unwrap_or_default().to_string();
            (id, format!("{title} — {size}"), note, pinned)
        })
        .collect()
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--apply-update") => {
            anyhow::ensure!(args.len() == 5, "update arguments");
            return updater::apply(
                std::path::Path::new(&args[2]),
                std::path::Path::new(&args[3]),
                args[4].parse()?,
            );
        }
        Some("--version") => {
            println!("supa-dev {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--check-updates" | "--download-update") => {
            let (tx, rx) = mpsc::channel();
            let output = std::thread::spawn(move || {
                for event in rx {
                    println!("{event:?}");
                }
            });
            let result = if args[1] == "--download-update" {
                updater::download_latest(&tx, &AtomicBool::new(false))
            } else {
                updater::check(&tx, &AtomicBool::new(false))
            };
            drop(tx);
            let _ = output.join();
            return result;
        }
        Some("--diagnose" | "--bootstrap") => {
            let (tx, rx) = mpsc::channel();
            let logger = std::thread::spawn(move || {
                for event in rx {
                    eprintln!("{event:?}");
                }
            });
            let python = bootstrap::ensure(&tx, &AtomicBool::new(false))?;
            drop(tx);
            let _ = logger.join();
            if args[1] == "--diagnose" {
                let output = config::command(python)
                    .arg(config::home().join("runtime/backend/scripts/manage.py"))
                    .arg("status")
                    .env("SUPA_DEV_HOME", config::home())
                    .env("PYTHONUTF8", "1")
                    .output()?;
                print!("{}", String::from_utf8_lossy(&output.stdout));
                anyhow::ensure!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return Ok(());
        }
        Some(other) => anyhow::bail!("Unknown argument: {other}"),
        None => {}
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(theme::WINDOW)
            .with_min_inner_size(theme::MIN_WINDOW),
        ..Default::default()
    };
    eframe::run_native(
        "Supa Dev",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        let _ = config::private_write(
            &config::home().join("last-error.log"),
            format!("{error:#}").as_bytes(),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod ui_tests {
    use super::*;
    #[test]
    fn sessions_list_pages_and_resets_on_new_results() {
        let mut list = Sessions::new();
        let items: Vec<_> = (0..12)
            .map(|i| serde_json::json!({"id": format!("session-{i:04}"), "title": "t", "when": "", "cwd": "p"}))
            .collect();
        list.loading = true;
        list.event(jobs::Event::Sessions(items.into()));
        list.event(jobs::Event::Done(true));
        assert!(!list.loading);
        assert_eq!(list.pages(), 3);
        list.page = 2;
        list.event(jobs::Event::Sessions(serde_json::json!([])));
        assert_eq!((list.page, list.pages()), (0, 1));
        list.event(jobs::Event::Error("first".into()));
        list.event(jobs::Event::Error("summary".into()));
        assert_eq!(list.error.as_deref(), Some("first"));
    }
    fn app() -> App {
        static HOME: std::sync::Once = std::sync::Once::new();
        // SAFETY: set once, before any handler under test saves; handlers persist settings
        // and must never write to the developer's real data directory.
        HOME.call_once(|| unsafe {
            std::env::set_var(
                "SUPA_DEV_HOME",
                std::env::temp_dir().join("supa-dev-ui-tests"),
            )
        });
        App::from_settings(config::Settings::default(), config::Secrets::default())
    }
    #[test]
    fn first_launch_and_missing_key_show_wizard_but_completed_setup_does_not() {
        assert_eq!(app().wizard, Some(WizardStep::Mode));
        let settings = config::Settings {
            setup_completed: true,
            ..Default::default()
        };
        assert_eq!(
            App::from_settings(settings.clone(), config::Secrets::default()).wizard,
            Some(WizardStep::Mode)
        );
        assert!(
            App::from_settings(
                settings,
                config::Secrets {
                    qwen: "synthetic-only".into(),
                    ..Default::default()
                }
            )
            .wizard
            .is_none()
        );
        let legacy: config::Settings =
            serde_json::from_str(r#"{"auto_updates":false,"workspace":"workspace"}"#).unwrap();
        assert_eq!(
            App::from_settings(
                legacy,
                config::Secrets {
                    qwen: "synthetic-only".into(),
                    ..Default::default()
                }
            )
            .wizard,
            Some(WizardStep::Mode)
        );
    }
    #[test]
    fn local_mode_skips_the_cloud_key_in_the_wizard() {
        let mut app = app();
        app.wizard = Some(WizardStep::Access);
        app.advance_wizard();
        assert_eq!(app.wizard, Some(WizardStep::Access));
        assert!(app.error.is_some());
        app.settings.mode = Mode::Local;
        app.advance_wizard();
        assert_eq!(app.wizard, Some(WizardStep::Workspace));
        let local = config::Settings {
            setup_completed: true,
            mode: Mode::Local,
            ..Default::default()
        };
        assert!(
            App::from_settings(local, config::Secrets::default())
                .wizard
                .is_none()
        );
    }
    #[test]
    fn mode_switch_saves_and_queues_configure_only_when_idle() {
        let mut idle = app();
        idle.set_mode(Mode::Cloud);
        assert_eq!(idle.settings.mode, Mode::Cloud);
        assert_eq!(idle.pending, Some(jobs::Action::Configure));
        assert!(!idle.mode_note);
        let mut busy = app();
        busy.busy = true;
        busy.set_mode(Mode::Local);
        assert_eq!(busy.settings.mode, Mode::Local);
        assert_eq!(busy.pending, None);
        assert!(busy.mode_note);
    }
    #[test]
    fn unpinned_local_models_cannot_be_chosen() {
        let registry = config::local_models();
        let models = registry["models"].as_array().unwrap();
        let choices = local_choices();
        assert_eq!(choices.len(), models.len());
        for (model, (id, _, note, pinned)) in models.iter().zip(&choices) {
            assert_eq!(model["id"], id.as_str());
            assert_eq!(*pinned, model["sha256"].is_string());
            assert!(*pinned || note.contains("SHA-256"));
        }
        assert!(choices.iter().any(|choice| choice.3));
    }
    #[test]
    fn every_secret_is_redacted_from_the_log() {
        let mut app = app();
        app.secrets = config::Secrets {
            qwen: "synthetic-qwen".into(),
            kitani: "synthetic-kitani".into(),
            custom: "synthetic-custom".into(),
            hf: "synthetic-hf".into(),
        };
        app.log("synthetic-qwen synthetic-kitani synthetic-custom synthetic-hf".into());
        let line = app.logs.last().unwrap();
        assert!(
            app.secrets
                .all()
                .iter()
                .all(|secret| !line.contains(secret))
        );
        assert_eq!(line.matches("[ключ скрыт]").count(), 4);
    }
    #[test]
    fn switching_provider_resets_cloud_model_to_its_default() {
        let providers = config::providers();
        let mut app = app();
        app.set_provider("kitani");
        assert_eq!(
            app.settings.cloud_model,
            providers["kitani"]["defaultModel"]
        );
        app.settings.cloud_model = "synthetic-model".into();
        app.set_provider("kitani");
        assert_eq!(app.settings.cloud_model, "synthetic-model");
        app.set_provider("qwencloud");
        assert_eq!(
            app.settings.cloud_model,
            providers["qwencloud"]["defaultModel"]
        );
    }
    #[test]
    fn model_tile_shows_download_progress_moe_split_and_cloud_mode() {
        let mut app = app();
        app.status = serde_json::json!({"model": {"state": "downloaded", "title": "M",
            "cpuExpertLayers": 12, "expertLayers": 40}});
        let (_, state, lines) = app.tile("model", "");
        assert_eq!(state, "Скачана, выгружена");
        assert_eq!(lines, ["M", "Эксперты MoE на CPU: 12 из 40"]);
        app.busy = true;
        app.progress = (format!("{MODEL_DOWNLOAD}: 1.0 / 33.1 GB"), 0.42);
        assert_eq!(app.tile("model", "").1, "Скачивается 42 %");
        app.settings.mode = Mode::Cloud;
        assert_eq!(app.tile("lmstudio", "").1, "Не нужна в этом режиме");
    }
    #[test]
    fn failed_or_cancelled_installation_never_completes_wizard() {
        let mut app = app();
        app.wizard = Some(WizardStep::Install);
        app.busy = true;
        app.active_action = Some(jobs::Action::Install);
        app.operation_finished(false);
        assert_eq!(app.wizard, Some(WizardStep::Install));
        assert!(!app.busy);
        app.active_action = Some(jobs::Action::Inspect);
        app.operation_finished(true);
        assert_eq!(app.wizard, Some(WizardStep::Install));
        app.active_action = Some(jobs::Action::Install);
        app.operation_finished(true);
        assert_eq!(app.wizard, Some(WizardStep::Ready));
    }
    #[test]
    fn update_download_does_not_complete_or_block_environment_work() {
        let mut app = app();
        app.busy = true;
        app.active_action = Some(jobs::Action::Install);
        app.progress = ("installation".into(), 0.5);
        app.update_checking = true;
        app.update_event(jobs::Event::Progress("download".into(), 0.1));
        app.update_event(jobs::Event::Done(true));
        assert!(app.busy);
        assert_eq!(app.progress.0, "installation");
        assert!(!app.update_checking);
    }
    #[test]
    fn update_prompt_waits_for_download_and_later_suppresses_same_version() {
        let mut app = app();
        let pending = updater::Update {
            version: "9.0.0".into(),
            path: None,
        };
        app.update_event(jobs::Event::Update(pending));
        assert!(!app.update_prompt);
        let ready = updater::Update {
            version: "9.0.0".into(),
            path: Some("synthetic-update".into()),
        };
        app.update_event(jobs::Event::Update(ready.clone()));
        assert!(app.update_prompt);
        app.postpone_update();
        assert!(!app.update_prompt);
        app.update_event(jobs::Event::Update(ready));
        assert!(!app.update_prompt);
        app.update_event(jobs::Event::Update(updater::Update {
            version: "9.0.1".into(),
            path: Some("synthetic-update".into()),
        }));
        assert!(app.update_prompt);
    }
}
