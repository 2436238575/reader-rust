//! 多发音人 TTS：Rust 管任务/正文/存储，Python worker 管文本算法与模型调用。
//!
//! 首个垂直切片采用文件持久化：角色表、章节 manifest 与 WAV 重启后仍可读取；
//! 任务注册表沿用 TaskService 的进程内生命周期。每本书同时只跑一个 TTS 任务。

use crate::{
    api::problem::{ErrorCode, Problem},
    model::{ai_model::AiSpeechModelConfig, book::Book, book_chapter::BookChapter},
    service::{
        agent_sidecar_service::{
            resolve_sidecar_dir, sidecar_env_allowlist, split_command, venv_python,
            AgentSidecarService,
        },
        ai_model_service::AiModelService,
        book_service::BookService,
        book_source_service::BookSourceService,
        local_epub_book::{is_local_epub_origin, is_local_epub_url, LocalEpubBookService},
        local_txt_book::{is_local_txt_origin, is_local_txt_url, LocalTxtBookService},
        task_service::{TaskKind, TaskProgress, TaskService, TaskState, TaskView},
    },
    util::{safe_path::resolve_within, text::repair_encoded_url, time::now_ts},
};
use serde_json::{json, Value};
use sha2::Digest;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

const PROTOCOL_VERSION: u32 = 1;
/// MiMo 预设音色（与 sidecar tts_worker.mimo_tts.MIMO_VOICES 同源）：
/// 手动为角色指定后合成走该音色，不再调用 voicedesign
pub const MIMO_PRESET_VOICES: &[&str] = &["冰糖", "茉莉", "苏打", "白桦", "mimo_default"];
const DEFAULT_COMMAND: &str = "python -m tts_worker";
const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;
const MAX_EXPORT_CHAPTERS: usize = 10_000;
const MAX_NDJSON_LINE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
struct TextModelSettings {
    base_url: String,
    api_key: String,
    model: String,
}

#[derive(Clone)]
struct Settings {
    enabled: bool,
    command: String,
    timeout: Duration,
    simple_text: TextModelSettings,
    complex_text: TextModelSettings,
    rollout_enabled: bool,
    allow_private: bool,
}

impl Settings {
    fn from_env() -> Self {
        fn flag(key: &str) -> bool {
            std::env::var(key).is_ok_and(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
        }
        fn text(key: &str, default: &str) -> String {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_string())
        }
        let timeout_secs = std::env::var("TTS_WORKER_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(7200);
        let profile = |name: &str| TextModelSettings {
            base_url: text(&format!("TTS_TEXT_{name}_BASE_URL"), "")
                .trim_end_matches('/')
                .to_string(),
            api_key: text(&format!("TTS_TEXT_{name}_API_KEY"), ""),
            model: text(&format!("TTS_TEXT_{name}_MODEL"), ""),
        };
        let simple_text = profile("SIMPLE");
        let complex_text = profile("COMPLEX");
        Self {
            enabled: !std::env::var("TTS_ENABLED").is_ok_and(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "off"
                )
            }),
            command: text("TTS_WORKER_COMMAND", DEFAULT_COMMAND),
            timeout: Duration::from_secs(timeout_secs),
            simple_text,
            complex_text,
            rollout_enabled: flag("TTS_ROLLOUT_ENABLED"),
            // worker 只访问服务端显式配置的两个固定端点且不跟随重定向；白名单模式
            // 也允许私网，但实际可访问主机仍由本服务的端点配置决定。
            allow_private: flag("ALLOW_PRIVATE_NETWORK")
                || !text("PRIVATE_NETWORK_WHITELIST", "").is_empty(),
        }
    }
}

#[derive(Clone)]
pub struct TtsService {
    book_service: Arc<BookService>,
    book_source_service: Arc<BookSourceService>,
    local_txt: Arc<LocalTxtBookService>,
    local_epub: Arc<LocalEpubBookService>,
    agent_sidecar: Arc<AgentSidecarService>,
    ai_models: Arc<AiModelService>,
    tasks: Arc<TaskService>,
    settings: Settings,
    root: PathBuf,
    sidecar_dir: PathBuf,
    active_books: Arc<Mutex<HashSet<String>>>,
}

struct BookReservation {
    active: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for BookReservation {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

struct JobGuard {
    tasks: Arc<TaskService>,
    id: String,
    _reservation: BookReservation,
    done: bool,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.done {
            self.tasks.finish(
                &self.id,
                TaskState::Failed,
                Some(Problem::new(ErrorCode::Internal).detail("TTS 工作器异常退出")),
            );
        }
    }
}

#[derive(Clone)]
enum JobKind {
    Cast {
        top: u32,
        min_turns: u32,
        refresh: bool,
    },
    Chapter {
        chapter_index: usize,
        chapters: Vec<BookChapter>,
        refresh: bool,
    },
}

impl TtsService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        book_service: Arc<BookService>,
        book_source_service: Arc<BookSourceService>,
        local_txt: Arc<LocalTxtBookService>,
        local_epub: Arc<LocalEpubBookService>,
        agent_sidecar: Arc<AgentSidecarService>,
        ai_models: Arc<AiModelService>,
        tasks: Arc<TaskService>,
        storage_dir: &str,
    ) -> Self {
        Self {
            book_service,
            book_source_service,
            local_txt,
            local_epub,
            agent_sidecar,
            ai_models,
            tasks,
            settings: Settings::from_env(),
            root: absolute_root(storage_dir),
            sidecar_dir: resolve_sidecar_dir(),
            active_books: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub async fn start_cast(
        &self,
        user_ns: &str,
        book_id: &str,
        top: u32,
        min_turns: u32,
        refresh: bool,
        idempotency_key: Option<&str>,
    ) -> Result<TaskView, Problem> {
        self.ensure_ready().await?;
        let book = self.load_book(user_ns, book_id).await?;
        self.start(
            user_ns,
            book,
            JobKind::Cast {
                top,
                min_turns,
                refresh,
            },
            idempotency_key,
        )
    }

    pub async fn start_chapter(
        &self,
        user_ns: &str,
        book_id: &str,
        chapter_index: usize,
        refresh: bool,
        idempotency_key: Option<&str>,
    ) -> Result<TaskView, Problem> {
        self.ensure_ready().await?;
        let book = self.load_book(user_ns, book_id).await?;
        if !self.cast_path(user_ns, book_id)?.is_file() {
            return Err(Problem::new(ErrorCode::Conflict).detail("请先生成书级角色表"));
        }
        let chapters = self
            .agent_sidecar
            .load_chapter_list(user_ns, &book)
            .await
            .map_err(Problem::from)?;
        if chapters.is_empty() || chapter_index >= chapters.len() {
            return Err(Problem::new(ErrorCode::ChapterNotFound).detail("章节不存在"));
        }
        self.start(
            user_ns,
            book,
            JobKind::Chapter {
                chapter_index,
                chapters,
                refresh,
            },
            idempotency_key,
        )
    }

    fn start(
        &self,
        user_ns: &str,
        book: Book,
        kind: JobKind,
        idempotency_key: Option<&str>,
    ) -> Result<TaskView, Problem> {
        if let Some(key) = idempotency_key {
            if let Some(task) = self.tasks.find_idempotent(user_ns, key) {
                return Ok(task);
            }
        }
        let book_id = book.book_id.clone().unwrap_or_default();
        let reservation = self.reserve(user_ns, &book_id)?;
        let task_kind = match kind {
            JobKind::Cast { .. } => TaskKind::TtsCast,
            JobKind::Chapter { .. } => TaskKind::TtsChapter,
        };
        let mut progress = TaskProgress::new(
            1,
            if matches!(kind, JobKind::Cast { .. }) {
                "book"
            } else {
                "chapter"
            },
        );
        progress.subject_id = Some(book_id.clone());
        progress.phase = Some("queued".to_string());
        let (task, replayed) =
            self.tasks
                .create_with_idempotency(user_ns, task_kind, progress, idempotency_key)?;
        if replayed {
            return Ok(task);
        }
        let service = Arc::new(self.clone());
        let task_id = task.id.clone();
        let ns = user_ns.to_string();
        let join = tokio::spawn(async move {
            service.run_task(task_id, ns, book, kind, reservation).await;
        });
        self.tasks.register_worker(&task.id, join.abort_handle());
        Ok(task)
    }

    fn reserve(&self, user_ns: &str, book_id: &str) -> Result<BookReservation, Problem> {
        let key = format!("{user_ns}\0{book_id}");
        let mut active = self.active_books.lock().unwrap_or_else(|e| e.into_inner());
        if !active.insert(key.clone()) {
            return Err(
                Problem::new(ErrorCode::TaskAlreadyRunning).detail("该书已有 TTS 任务进行中")
            );
        }
        Ok(BookReservation {
            active: self.active_books.clone(),
            key,
        })
    }

    async fn ensure_ready(&self) -> Result<AiSpeechModelConfig, Problem> {
        if !self.settings.enabled {
            return Err(Problem::new(ErrorCode::ValidationFailed).detail("多发音人 TTS 未启用"));
        }
        let speech = self.ai_models.get().await.map_err(Problem::from)?.speech;
        for (name, model) in [
            ("SIMPLE", &self.settings.simple_text),
            ("COMPLEX", &self.settings.complex_text),
        ] {
            if model.base_url.is_empty() || model.api_key.is_empty() || model.model.is_empty() {
                return Err(Problem::new(ErrorCode::ValidationFailed).detail(format!(
                    "TTS_TEXT_{name}_BASE_URL / API_KEY / MODEL 必须完整配置"
                )));
            }
        }
        if !speech.enabled || speech.base_url.is_empty() || speech.api_key.is_empty() {
            return Err(
                Problem::new(ErrorCode::ValidationFailed).detail("缺少可用的 AI_SPEECH_* 配置")
            );
        }
        if speech.protocol != crate::model::ai_model::AI_SPEECH_PROTOCOL_MIMO_CHAT {
            return Err(Problem::new(ErrorCode::ValidationFailed)
                .detail("多发音人 TTS 需要 AI_SPEECH_PROTOCOL=mimo_chat"));
        }
        for endpoint in [
            &self.settings.simple_text.base_url,
            &self.settings.complex_text.base_url,
            &speech.base_url,
        ] {
            crate::crawler::url_guard::ensure_outbound_url_str_allowed(endpoint)
                .await
                .map_err(|error| Problem::new(ErrorCode::UpstreamBlocked).detail(error))?;
        }
        Ok(speech)
    }

    async fn run_task(
        self: Arc<Self>,
        task_id: String,
        user_ns: String,
        book: Book,
        kind: JobKind,
        reservation: BookReservation,
    ) {
        self.tasks.mark_running(&task_id);
        let Some((cancel, notify)) = self.tasks.cancellation(&task_id) else {
            return;
        };
        let mut guard = JobGuard {
            tasks: self.tasks.clone(),
            id: task_id.clone(),
            _reservation: reservation,
            done: false,
        };
        if cancel.load(Ordering::SeqCst) {
            self.tasks.finish(&task_id, TaskState::Cancelled, None);
            guard.done = true;
            return;
        }
        let execution = self.execute(&task_id, &user_ns, &book, kind.clone(), &cancel);
        let outcome = tokio::select! {
            _ = notify.notified() => {
                self.tasks.finish(&task_id, TaskState::Cancelled, None);
                guard.done = true;
                return;
            }
            result = timeout(self.settings.timeout, execution) => result,
        };
        let result = match outcome {
            Ok(Ok(value)) => value,
            Ok(Err(problem)) => {
                self.tasks
                    .finish(&task_id, TaskState::Failed, Some(problem));
                guard.done = true;
                return;
            }
            Err(_) => {
                self.tasks.finish(
                    &task_id,
                    TaskState::Failed,
                    Some(Problem::new(ErrorCode::ProcessingTimeout).detail("TTS 任务超时")),
                );
                guard.done = true;
                return;
            }
        };
        if cancel.load(Ordering::SeqCst) {
            self.tasks.finish(&task_id, TaskState::Cancelled, None);
            guard.done = true;
            return;
        }
        let book_id = book.book_id.as_deref().unwrap_or_default();
        let href = match kind {
            JobKind::Cast { .. } => format!("/v1/books/{book_id}/tts/cast"),
            JobKind::Chapter { chapter_index, .. } => {
                format!("/v1/books/{book_id}/tts/chapters/{chapter_index}")
            }
        };
        self.tasks.set_result_href(&task_id, href);
        self.tasks.emit_progress_with_phase(
            &task_id,
            1,
            1,
            Some("TTS 任务完成".to_string()),
            Some("done".to_string()),
        );
        self.tasks.finish(&task_id, TaskState::Succeeded, None);
        let _ = result;
        guard.done = true;
    }

    async fn execute(
        &self,
        task_id: &str,
        user_ns: &str,
        book: &Book,
        kind: JobKind,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value, Problem> {
        let book_id = book.book_id.as_deref().unwrap_or_default();
        let book_root = self.book_root(user_ns, book_id)?;
        let job_dir = book_root.join("jobs").join(task_id);
        tokio::fs::create_dir_all(&job_dir)
            .await
            .map_err(storage_error)?;
        let (operation, chapter_index, chapters, refresh, top, min_turns) = match kind {
            JobKind::Cast {
                top,
                min_turns,
                refresh,
            } => {
                let chapters = self
                    .agent_sidecar
                    .load_chapter_list(user_ns, book)
                    .await
                    .map_err(Problem::from)?;
                ("cast", None, chapters, refresh, top, min_turns)
            }
            JobKind::Chapter {
                chapter_index,
                chapters,
                refresh,
            } => ("chapter", Some(chapter_index), chapters, refresh, 30, 12),
        };
        if chapters.is_empty() || chapters.len() > MAX_EXPORT_CHAPTERS {
            return Err(
                Problem::new(ErrorCode::ValidationFailed).detail("章节数量为空或超过 TTS 导出上限")
            );
        }
        self.tasks.emit_progress_with_phase(
            task_id,
            0,
            chapters.len() as u32,
            Some("导出朗读正文".to_string()),
            Some("loading".to_string()),
        );
        let selected: Vec<BookChapter> = if let Some(index) = chapter_index {
            let from = index.saturating_sub(1);
            chapters[from..=index].to_vec()
        } else {
            chapters
        };
        // 角色表导出容忍纯图章节（封面/插图页没有可朗读文本，跳过）；
        // 单章任务只有目标章为空才是错误，陪跑的前一章同样跳过
        let required_chapter_index = chapter_index.map(|index| index as i32);
        self.export_text(
            &job_dir,
            user_ns,
            book,
            &selected,
            task_id,
            cancel,
            required_chapter_index,
        )
        .await?;
        let speech = self.ensure_ready().await?;
        let cast_path = self
            .cast_path(user_ns, book_id)?
            .to_string_lossy()
            .to_string();
        let frame = json!({
            "type": "run",
            "protocol": PROTOCOL_VERSION,
            "job": {
                "operation": operation,
                "jobDir": job_dir,
                "bookName": book.name,
                "bookId": book_id,
                "chapterIndex": chapter_index,
                "castPath": cast_path,
                "top": top,
                "minTurns": min_turns,
                "refresh": refresh,
                "config": {
                    "textModels": {
                        "simple": {
                            "baseUrl": self.settings.simple_text.base_url,
                            "apiKey": self.settings.simple_text.api_key,
                            "model": self.settings.simple_text.model,
                        },
                        "complex": {
                            "baseUrl": self.settings.complex_text.base_url,
                            "apiKey": self.settings.complex_text.api_key,
                            "model": self.settings.complex_text.model,
                        },
                    },
                    "AI_SPEECH_BASE_URL": speech.base_url,
                    "AI_SPEECH_API_KEY": speech.api_key,
                    "AI_SPEECH_MODEL": speech.model,
                    "TTS_TEXT_CACHE_DIR": self.root.join("cache").join("text"),
                    "audioCacheDir": self.root.join("cache").join("audio"),
                    "rolloutEnabled": self.settings.rollout_enabled,
                    "TTS_ROLLOUT_DIR": self.root.parent().unwrap_or(&self.root).join("rollout"),
                    "allowPrivate": self.settings.allow_private,
                }
            }
        });
        let result = self.run_worker(task_id, frame).await?;
        self.install_result(user_ns, book_id, &job_dir, chapter_index, &result)
            .await?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    async fn export_text(
        &self,
        job_dir: &Path,
        user_ns: &str,
        book: &Book,
        chapters: &[BookChapter],
        task_id: &str,
        cancel: &Arc<AtomicBool>,
        required_chapter_index: Option<i32>,
    ) -> Result<(), Problem> {
        let mut output = String::new();
        let mut exported = 0usize;
        for (position, chapter) in chapters.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err(Problem::new(ErrorCode::Conflict).detail("任务已取消"));
            }
            let content = self.fetch_chapter_content(user_ns, book, chapter).await?;
            let text = to_plaintext(&content);
            if text.trim().is_empty() {
                // 封面、插图页等纯图章节没有可朗读文本。worker 侧按章号定位、
                // 天然容忍缺章（previous_chapter_tail 按最近可用章取上下文），
                // 所以导出侧直接跳过即可；只有任务的目标章为空才是真错误。
                if required_chapter_index == Some(chapter.index) {
                    return Err(Problem::new(ErrorCode::ValidationFailed)
                        .detail(format!("第 {} 章没有可用正文", chapter.index + 1)));
                }
                self.tasks.emit_progress_with_phase(
                    task_id,
                    (position + 1) as u32,
                    chapters.len() as u32,
                    Some(format!(
                        "第 {} 章无正文（图片章节），已跳过",
                        chapter.index + 1
                    )),
                    Some("loading".to_string()),
                );
                continue;
            }
            exported += 1;
            output.push_str(&format!("第{}章 {}\n", chapter.index + 1, chapter.title));
            output.push_str(&text);
            output.push_str("\n\n");
            if output.len() > MAX_EXPORT_BYTES {
                return Err(
                    Problem::new(ErrorCode::PayloadTooLarge).detail("TTS 正文导出超过 64MB")
                );
            }
            self.tasks.emit_progress_with_phase(
                task_id,
                (position + 1) as u32,
                chapters.len() as u32,
                Some(format!("已导出 {}/{} 章", position + 1, chapters.len())),
                Some("loading".to_string()),
            );
        }
        if exported == 0 {
            return Err(Problem::new(ErrorCode::ValidationFailed)
                .detail("没有可用正文：整本书可能都是图片章节，无法生成多发音人内容"));
        }
        tokio::fs::write(job_dir.join("input.txt"), output)
            .await
            .map_err(storage_error)
    }

    async fn run_worker(&self, task_id: &str, frame: Value) -> Result<Value, Problem> {
        let (mut program, args) = split_command(&self.settings.command).ok_or_else(|| {
            Problem::new(ErrorCode::ValidationFailed).detail("TTS_WORKER_COMMAND 为空")
        })?;
        if self.settings.command == DEFAULT_COMMAND {
            if let Some(python) = venv_python(&self.sidecar_dir) {
                program = python.to_string_lossy().to_string();
            }
        }
        let mut command = Command::new(&program);
        command
            .args(args)
            .current_dir(&self.sidecar_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_clear();
        for (key, value) in sidecar_env_allowlist() {
            command.env(key, value);
        }
        #[cfg(windows)]
        {
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|error| {
            Problem::new(ErrorCode::UpstreamFailed).detail(format!("TTS worker 启动失败：{error}"))
        })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Problem::new(ErrorCode::Internal).detail("worker stdout 不可用"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Problem::new(ErrorCode::Internal).detail("worker stderr 不可用"))?;
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(target: "tts_worker", "{line}");
            }
        });
        let mut lines = BufReader::new(stdout).lines();
        let ready = timeout(Duration::from_secs(15), lines.next_line())
            .await
            .map_err(|_| Problem::new(ErrorCode::ProcessingTimeout).detail("worker 握手超时"))?
            .map_err(|error| Problem::new(ErrorCode::UpstreamFailed).detail(error.to_string()))?
            .ok_or_else(|| Problem::new(ErrorCode::UpstreamFailed).detail("worker 提前退出"))?;
        let ready: Value = serde_json::from_str(&ready)
            .map_err(|_| Problem::new(ErrorCode::UpstreamFailed).detail("worker 握手帧无效"))?;
        if ready.get("type").and_then(Value::as_str) != Some("ready")
            || ready.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION as u64)
        {
            return Err(Problem::new(ErrorCode::UpstreamFailed).detail("worker 协议不匹配"));
        }
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| Problem::new(ErrorCode::Internal).detail("worker stdin 不可用"))?;
        let mut payload = serde_json::to_vec(&frame)
            .map_err(|error| Problem::new(ErrorCode::Internal).detail(error.to_string()))?;
        payload.push(b'\n');
        stdin
            .write_all(&payload)
            .await
            .map_err(|error| Problem::new(ErrorCode::UpstreamFailed).detail(error.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|error| Problem::new(ErrorCode::UpstreamFailed).detail(error.to_string()))?;
        while let Some(line) = lines
            .next_line()
            .await
            .map_err(|error| Problem::new(ErrorCode::UpstreamFailed).detail(error.to_string()))?
        {
            if line.len() > MAX_NDJSON_LINE_BYTES {
                return Err(Problem::new(ErrorCode::UpstreamFailed).detail("worker 返回帧过大"));
            }
            let value: Value = serde_json::from_str(&line)
                .map_err(|_| Problem::new(ErrorCode::UpstreamFailed).detail("worker 返回帧无效"))?;
            match value.get("type").and_then(Value::as_str) {
                Some("progress") => {
                    let done = value.get("done").and_then(Value::as_u64).unwrap_or(0) as u32;
                    let total = value.get("total").and_then(Value::as_u64).unwrap_or(1) as u32;
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("处理中")
                        .to_string();
                    let phase = value
                        .get("phase")
                        .and_then(Value::as_str)
                        .unwrap_or("working")
                        .to_string();
                    self.tasks.emit_progress_with_phase(
                        task_id,
                        done,
                        total,
                        Some(message),
                        Some(phase),
                    );
                }
                Some("result") => {
                    let _ = child.wait().await;
                    return Ok(value.get("result").cloned().unwrap_or_else(|| json!({})));
                }
                Some("error") => {
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("worker 执行失败");
                    return Err(Problem::new(ErrorCode::UpstreamFailed).detail(message.to_string()));
                }
                _ => {}
            }
        }
        Err(Problem::new(ErrorCode::UpstreamFailed).detail("TTS worker 意外退出"))
    }

    async fn install_result(
        &self,
        user_ns: &str,
        book_id: &str,
        job_dir: &Path,
        chapter_index: Option<usize>,
        result: &Value,
    ) -> Result<(), Problem> {
        let book_root = self.book_root(user_ns, book_id)?;
        if let Some(cast_file) = result.get("castFile").and_then(Value::as_str) {
            let source = Path::new(cast_file);
            if !source.starts_with(job_dir) {
                return Err(Problem::new(ErrorCode::Internal).detail("worker 角色表路径越界"));
            }
            let cast_dir = book_root.join("cast");
            tokio::fs::create_dir_all(&cast_dir)
                .await
                .map_err(storage_error)?;
            let target = cast_dir.join("descriptions.json");
            // 重新生成不覆盖手动维护的内容：锁定条目原样保留，手动指定的
            // 预设音色贴回同名新条目；旧表锁定但新表没再出现的角色追加保留
            let previous = read_json(target.clone()).await.ok();
            let fresh = read_json(source.to_path_buf())
                .await
                .map_err(|_| Problem::new(ErrorCode::Internal).detail("worker 角色表无效"))?;
            let merged = merge_manual_characters(previous, fresh);
            tokio::fs::write(
                &target,
                serde_json::to_vec_pretty(&merged).map_err(internal_error)?,
            )
            .await
            .map_err(storage_error)?;
        }
        if let Some(index) = chapter_index {
            let audio = Path::new(
                result
                    .get("audioFile")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Problem::new(ErrorCode::Internal).detail("worker 缺少音频路径")
                    })?,
            );
            if !audio.starts_with(&book_root) || !audio.is_file() {
                return Err(Problem::new(ErrorCode::Internal).detail("worker 音频路径无效"));
            }
            let relative = audio
                .strip_prefix(&book_root)
                .map_err(|_| Problem::new(ErrorCode::Internal).detail("音频路径越界"))?;
            let chapter_dir = book_root.join("chapters").join(index.to_string());
            tokio::fs::create_dir_all(&chapter_dir)
                .await
                .map_err(storage_error)?;
            if let Some(plan) = result.get("planFile").and_then(Value::as_str) {
                tokio::fs::copy(plan, chapter_dir.join("plan.json"))
                    .await
                    .map_err(storage_error)?;
            }
            // 语音档 MP3 不需要搬运：worker 的拼接产物（full.wav / full.mp3）
            // 本就落在 audioPath 同目录，audio_file 按同目录探测优先返回 MP3
            let created_at = now_ts();
            let mut manifest = result.clone();
            manifest["bookId"] = json!(book_id);
            manifest["audioPath"] = json!(relative.to_string_lossy().replace('\\', "/"));
            // 版本参数让浏览器按 immutable 长缓存整章音频；重新生成后
            // createdAt 变化即新 URL，天然绕开旧缓存
            manifest["audioUrl"] = json!(format!(
                "/v1/books/{book_id}/tts/chapters/{index}/audio?v={created_at}"
            ));
            manifest["createdAt"] = json!(created_at);
            manifest["castFile"] = Value::Null;
            manifest["planFile"] = Value::Null;
            manifest["audioFile"] = Value::Null;
            tokio::fs::write(
                chapter_dir.join("manifest.json"),
                serde_json::to_vec_pretty(&manifest)
                    .map_err(|e| Problem::new(ErrorCode::Internal).detail(e.to_string()))?,
            )
            .await
            .map_err(storage_error)?;
        }
        Ok(())
    }

    pub async fn cast_json(&self, user_ns: &str, book_id: &str) -> Result<Value, Problem> {
        let path = self.cast_path(user_ns, book_id)?;
        let mut cast = read_json(path).await?;
        if let Some(object) = cast.as_object_mut() {
            let count = object
                .get("characters")
                .and_then(Value::as_array)
                .map(|items| items.len())
                .unwrap_or(0);
            object.insert("operation".to_string(), json!("cast"));
            object.insert("characterCount".to_string(), json!(count));
        }
        Ok(cast)
    }

    /// 手动编辑一个角色：音色描述变化重算 descriptionVersion 与整表
    /// castVersion（章节音频据此显示过期）；presets/锁定/别名单独更新。
    pub async fn update_character(
        &self,
        user_ns: &str,
        book_id: &str,
        character_id: &str,
        update: CharacterUpdate,
    ) -> Result<Value, Problem> {
        let path = self.cast_path(user_ns, book_id)?;
        let mut cast: Value = read_json(path).await?;
        let version = {
            let characters = cast
                .get_mut("characters")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| Problem::new(ErrorCode::Internal).detail("角色表格式无效"))?;
            let item = characters
                .iter_mut()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(character_id))
                .ok_or_else(|| Problem::new(ErrorCode::NotFound).detail("角色不存在"))?;
            let Some(object) = item.as_object_mut() else {
                return Err(Problem::new(ErrorCode::Internal).detail("角色条目格式无效"));
            };
            if let Some(voice) = update.voice_description {
                let hints = object
                    .get("performanceHints")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                object.insert("voiceDescription".to_string(), json!(voice));
                object.insert(
                    "descriptionVersion".to_string(),
                    json!(description_version_of(&voice, &hints)),
                );
            }
            if let Some(gender) = update.gender {
                object.insert("gender".to_string(), json!(gender));
            }
            if let Some(age) = update.age {
                object.insert("age".to_string(), json!(age));
            }
            if let Some(aliases) = update.aliases {
                object.insert("aliases".to_string(), json!(aliases));
            }
            match update.preset_voice.as_deref() {
                Some("") => {
                    object.remove("presetVoice");
                }
                Some(voice) => {
                    object.insert("presetVoice".to_string(), json!(voice));
                }
                None => {}
            }
            if let Some(locked) = update.locked {
                object.insert("locked".to_string(), json!(locked));
            }
            cast_version_of(characters)
        };
        if let Some(object) = cast.as_object_mut() {
            // 手动编辑改变角色内容，整体版本推进让既有章节音频显示过期
            object.insert("castVersion".to_string(), json!(version));
        }
        tokio::fs::write(
            self.cast_path(user_ns, book_id)?,
            serde_json::to_vec_pretty(&cast).map_err(internal_error)?,
        )
        .await
        .map_err(storage_error)?;
        self.cast_json(user_ns, book_id).await
    }

    pub async fn chapter_json(
        &self,
        user_ns: &str,
        book_id: &str,
        chapter_index: usize,
    ) -> Result<Value, Problem> {
        let path = self
            .book_root(user_ns, book_id)?
            .join("chapters")
            .join(chapter_index.to_string())
            .join("manifest.json");
        read_json(path).await
    }

    pub async fn audio_file(
        &self,
        user_ns: &str,
        book_id: &str,
        chapter_index: usize,
    ) -> Result<(PathBuf, u64), Problem> {
        let root = self.book_root(user_ns, book_id)?;
        let manifest = self.chapter_json(user_ns, book_id, chapter_index).await?;
        let relative = manifest
            .get("audioPath")
            .and_then(Value::as_str)
            .ok_or_else(|| Problem::new(ErrorCode::NotFound).detail("音频不存在"))?;
        let path = resolve_within(&root, Path::new(relative))
            .ok_or_else(|| Problem::new(ErrorCode::NotFound).detail("音频路径无效"))?;
        // 拼接阶段有 ffmpeg 时产出的语音档 MP3：优先返回（流量约为 WAV
        // 的 1/8）；没有则照常 WAV
        if path.extension().is_some_and(|ext| ext == "wav") {
            let mp3 = path.with_extension("mp3");
            if let Ok(metadata) = tokio::fs::metadata(&mp3).await {
                return Ok((mp3, metadata.len()));
            }
        }
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|_| Problem::new(ErrorCode::NotFound).detail("音频不存在"))?;
        Ok((path, metadata.len()))
    }

    async fn load_book(&self, user_ns: &str, book_id: &str) -> Result<Book, Problem> {
        let row = self
            .book_service
            .book_repo()
            .get(user_ns, book_id)
            .await
            .map_err(Problem::from)?
            .ok_or_else(|| Problem::new(ErrorCode::BookNotFound).detail("书籍不存在"))?;
        Ok(Book {
            book_id: Some(row.book_id),
            book_url: row.book_url,
            book_source_id: row.book_source_id,
            toc_url: row.toc_url,
            name: row.name,
            author: row.author,
            ..Book::default()
        })
    }

    async fn fetch_chapter_content(
        &self,
        user_ns: &str,
        book: &Book,
        chapter: &BookChapter,
    ) -> Result<String, Problem> {
        if is_local_txt_url(&chapter.url) || is_local_txt_origin(&book.origin) {
            let url = local_chapter_url(&chapter.url, chapter.index);
            return self
                .local_txt
                .get_content(user_ns, &url)
                .await
                .map_err(Problem::from);
        }
        if is_local_epub_url(&chapter.url) || is_local_epub_origin(&book.origin) {
            let url = local_chapter_url(&chapter.url, chapter.index);
            return self
                .local_epub
                .get_content(user_ns, &url)
                .await
                .map_err(Problem::from);
        }
        let source_id = book
            .book_source_id
            .ok_or_else(|| Problem::new(ErrorCode::SourceNotFound).detail("书源不存在"))?;
        let source = self
            .book_source_service
            .get_by_id(user_ns, source_id)
            .await
            .map_err(Problem::from)?
            .ok_or_else(|| Problem::new(ErrorCode::SourceNotFound).detail("书源不存在"))?;
        self.book_service
            .get_content(
                user_ns,
                book.book_id.as_deref().unwrap_or_default(),
                &source,
                &repair_encoded_url(&chapter.url),
            )
            .await
            .map_err(Problem::from)
    }

    fn cast_path(&self, user_ns: &str, book_id: &str) -> Result<PathBuf, Problem> {
        Ok(self
            .book_root(user_ns, book_id)?
            .join("cast")
            .join("descriptions.json"))
    }

    fn book_root(&self, user_ns: &str, book_id: &str) -> Result<PathBuf, Problem> {
        if user_ns.len() > 64
            || !user_ns
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(Problem::new(ErrorCode::ValidationFailed).detail("用户命名空间无效"));
        }
        let canonical = crate::storage::db::repo::canonical_book_id(book_id)
            .ok_or_else(|| Problem::new(ErrorCode::BookNotFound).detail("书籍 ID 无效"))?;
        Ok(self.root.join(user_ns).join(canonical))
    }
}

/// 角色表的单字段手动更新（API 层完成校验后转入）
#[derive(Debug, Default)]
pub struct CharacterUpdate {
    pub voice_description: Option<String>,
    pub gender: Option<String>,
    pub age: Option<String>,
    pub aliases: Option<Vec<String>>,
    /// MiMo 预设音色；`Some("")` 表示清除，恢复按音色描述合成
    pub preset_voice: Option<String>,
    pub locked: Option<bool>,
}

/// 手动痕迹合并：锁定条目（locked=true）整条保留，手动指定的预设音色
/// 贴回同名新条目；旧表锁定但新表没再出现的角色追加在末尾不丢弃。
/// castVersion 按合并后的角色表重算，与 worker 侧 book_cast.cast_version 同公式。
fn merge_manual_characters(previous: Option<Value>, mut next: Value) -> Value {
    let Some(previous) = previous else {
        return next;
    };
    let prev_characters = previous
        .get("characters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(next_characters) = next
        .get_mut("characters")
        .and_then(Value::as_array_mut)
        .cloned()
    else {
        return next;
    };
    let is_locked = |item: &Value| item.get("locked").and_then(Value::as_bool) == Some(true);
    let mut merged: Vec<Value> = Vec::with_capacity(next_characters.len());
    let mut next_names: HashSet<String> = HashSet::new();
    for item in next_characters {
        let name = name_of(&item).to_string();
        next_names.insert(name.clone());
        match prev_characters
            .iter()
            .find(|prev| name_of(prev) == name.as_str() && !name.is_empty())
        {
            Some(prev) if is_locked(prev) => merged.push(prev.clone()),
            Some(prev) => {
                let mut item = item;
                if let Some(voice) = prev.get("presetVoice") {
                    item.as_object_mut()
                        .map(|object| object.insert("presetVoice".to_string(), voice.clone()));
                }
                merged.push(item);
            }
            None => merged.push(item),
        }
    }
    // 旧表锁定、新表不再出现的角色：用户手动维护的内容不丢
    for prev in &prev_characters {
        if is_locked(prev) && !next_names.contains(name_of(prev)) {
            merged.push(prev.clone());
        }
    }
    let version = cast_version_of(&merged);
    if let Some(object) = next.as_object_mut() {
        object.insert("characters".to_string(), Value::Array(merged));
        object.insert("castVersion".to_string(), json!(version));
    }
    next
}

fn name_of(item: &Value) -> &str {
    item.get("name").and_then(Value::as_str).unwrap_or("")
}

/// 与 sidecar book_cast.cast_version 同公式：角色表排序紧凑 JSON 的
/// sha256 前 20 个十六进制字符
fn cast_version_of(characters: &[Value]) -> String {
    let raw = serde_json::to_string(characters).unwrap_or_default();
    let digest = sha2::Sha256::digest(raw.as_bytes());
    hex::encode(&digest[..10])
}

/// 与 sidecar tts_eval.role_description_version 同公式：音色描述与表演
/// 提示的排序紧凑 JSON sha256 前 16 个十六进制字符（voice_ 前缀）。
/// 编辑音色后缓存指纹随之变化，旧音频不会被误复用。
fn description_version_of(voice: &str, hints: &Value) -> String {
    let material = json!({
        "performanceHints": hints,
        "voiceDescription": voice,
    });
    let raw = serde_json::to_string(&material).unwrap_or_default();
    let digest = sha2::Sha256::digest(raw.as_bytes());
    format!("voice_{}", hex::encode(&digest[..8]))
}

fn internal_error(error: serde_json::Error) -> Problem {
    tracing::warn!(%error, "TTS JSON 序列化失败");
    Problem::new(ErrorCode::Internal).detail("TTS 结果格式无效")
}

fn absolute_root(storage_dir: &str) -> PathBuf {
    let root = PathBuf::from(storage_dir).join("tts");
    if root.is_absolute() {
        root
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(root)
    }
}

fn local_chapter_url(url: &str, index: i32) -> String {
    let repaired = repair_encoded_url(url);
    if repaired.contains('#') {
        repaired
    } else {
        format!(
            "{}#{}",
            repaired.trim_end_matches('#'),
            index.max(0) as usize
        )
    }
}

fn storage_error(error: std::io::Error) -> Problem {
    tracing::warn!(%error, "TTS 存储操作失败");
    Problem::new(ErrorCode::Internal).detail("TTS 存储操作失败")
}

async fn read_json(path: PathBuf) -> Result<Value, Problem> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|_| Problem::new(ErrorCode::NotFound).detail("TTS 结果不存在"))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| Problem::new(ErrorCode::Internal).detail("TTS 结果格式无效"))
}

fn to_plaintext(content: &str) -> String {
    let without_script = crate::util::text::compiled_regex(
        r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>|<!--.*?-->",
    )
    .map(|re| re.replace_all(content, "").into_owned())
    .unwrap_or_else(|| content.to_string());
    let with_breaks = regex::Regex::new(r"(?i)<br\s*/?>|</(?:p|div|h[1-6]|li)\s*>")
        .map(|re| re.replace_all(&without_script, "\n").into_owned())
        .unwrap_or(without_script);
    with_breaks
        .lines()
        .map(|line| {
            let text = crate::util::text::strip_html_tags(line);
            // WHATWG 全量实体表（含 &mdash;/&hellip;/&ldquo; 等中文书源常见命名实体），
            // 数字实体同样覆盖；未识别的实体按字面文本保留
            html_escape::decode_html_entities(&text).into_owned()
        })
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_keeps_paragraphs_and_decodes_entities() {
        let text = to_plaintext(
            "<script>alert(1)</script><p>第一行&amp;说明</p><p>&#31532;二行<br>&#x7b2c;三行</p>",
        );
        assert_eq!(text, "第一行&说明\n第二行\n第三行");
        // 命名实体走 WHATWG 全量表；未识别的按字面保留
        let named = to_plaintext("<p>&mdash;&hellip;&ldquo;引&middot;号&rdquo;&amp;#31532;</p>");
        assert_eq!(named, "—…“引·号”&#31532;");
    }

    #[test]
    fn local_url_adds_missing_index() {
        assert_eq!(local_chapter_url("local-txt-test", 3), "local-txt-test#3");
        assert_eq!(local_chapter_url("local-txt-test#4", 3), "local-txt-test#4");
    }
}
