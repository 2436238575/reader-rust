use axum::Router;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

use crate::api::{self, AppState};
use crate::app::config::{self, AppConfig};
use crate::auth::{resolve_jwt_secret, AuthState};
use crate::crawler::http_client::HttpClient;
use crate::crawler::url_guard;
use crate::parser::rule_engine::RuleEngine;
use crate::service::{
    agent_sidecar_service::AgentSidecarService, ai_book_service::AiBookService,
    ai_model_service::AiModelService, book_group_service::BookGroupService,
    book_service::BookService, book_source_service::BookSourceService,
    chapter_content_service::ChapterContentService, image_service::ImageService,
    json_document_service::JsonDocumentService, local_epub_book::LocalEpubBookService,
    local_txt_book::LocalTxtBookService, user_service::UserService,
};
use crate::storage::{db, fs::storage_fs::StorageFs};

pub async fn run() -> anyhow::Result<()> {
    let cfg = config::load()?;

    // 初始化日志：控制台 + 文件双写（按天滚动到 <STORAGE_DIR>/logs/reader-rust.log.*，
    // 文件里不带 ANSI 颜色码；sidecar 的 stderr 经主进程 tracing 落同一个文件）。
    // _log_guard 保活非阻塞写线程，必须活到进程退出
    let logs_dir = std::path::Path::new(&cfg.storage_dir).join("logs");
    std::fs::create_dir_all(&logs_dir).ok();
    // max_log_files(14)：每次滚动时清掉最旧的日志文件，目录不再无上限增长
    // （此前按天滚动无保留期，一年会积累 365+ 个文件）。文件名与旧 daily()
    // 一致（reader-rust.log.YYYY-MM-DD），存量超限文件会在下一次滚动时被清掉
    let (log_writer, _log_guard) = tracing_appender::non_blocking(
        tracing_appender::rolling::RollingFileAppender::builder()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("reader-rust.log")
            .max_log_files(14)
            .build(&logs_dir)?,
    );
    use tracing_subscriber::prelude::*;
    tracing_subscriber::registry()
        .with(EnvFilter::new(cfg.log_level.clone()))
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(log_writer)
                .with_ansi(false),
        )
        .init();

    // 版本号随二进制编译期写死：从日志就能确认实例跑的是哪个发布版本
    tracing::info!("reader-rust {} starting", env!("CARGO_PKG_VERSION"));

    // 把 panic 也记录进 tracing，便于在日志里定位崩溃位置；
    // 同时保留默认行为（stderr + abort 策略交给运行时）
    let default_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(panic = %info, "进程内发生 panic");
        default_panic_hook(info);
    }));

    let state = build_state(cfg.clone()).await?;
    // WebDAV 上传临时文件与覆盖备份的清扫：启动一次 + 每 6 小时一次。
    // 不阻塞启动，失败只记日志（清扫本身对单个文件也是 best-effort）
    spawn_webdav_sweeper(&cfg.storage_dir);
    // 书架目录自动更新：0 关闭；首次扫描在一个周期之后，不阻塞启动
    if cfg.shelf_auto_update_interval_secs > 0 {
        spawn_shelf_toc_auto_updater(
            state.clone(),
            std::time::Duration::from_secs(cfg.shelf_auto_update_interval_secs),
        );
    }
    // 闲时正文预取：只补少量章节，入站空闲才跑；0/空配额关闭
    if cfg.shelf_prefetch_interval_secs > 0
        && cfg.shelf_prefetch_chapters_per_round > 0
        && cfg.shelf_prefetch_books_per_round > 0
    {
        spawn_shelf_prefetch_loop(
            state.clone(),
            std::time::Duration::from_secs(cfg.shelf_prefetch_interval_secs),
            crate::service::shelf_prefetch_service::ShelfPrefetchSettings {
                books_per_round: cfg.shelf_prefetch_books_per_round as usize,
                chapters_per_round: cfg.shelf_prefetch_chapters_per_round as usize,
                request_interval: std::time::Duration::from_millis(
                    cfg.shelf_prefetch_request_interval_ms,
                ),
                revalidate_ttl: std::time::Duration::from_secs(
                    cfg.shelf_prefetch_revalidate_ttl_secs,
                ),
                idle_threshold: std::time::Duration::from_secs(cfg.shelf_prefetch_idle_secs),
            },
        );
    }
    let app: Router = api::router::build_router(state);

    let addr = SocketAddr::new(cfg.server_host.parse()?, cfg.server_port);
    // 非环回监听 + 放行私网出站 = 把内网探测代理暴露给整个网络面，启动时明确提示
    if !addr.ip().is_loopback() && cfg.allow_private_network {
        tracing::warn!(
            "正在监听 {} 且 ALLOW_PRIVATE_NETWORK=true：公网/多用户部署建议显式设 \
             ALLOW_PRIVATE_NETWORK=false，否则出站抓取可直达内网地址",
            addr
        );
    }
    tracing::info!("listening on {}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await?;

    // watch 广播停机信号：graceful shutdown 与排空死线各持一个接收端
    let (shutdown_tx, _) = tokio::sync::watch::channel(false);
    let mut graceful_rx = shutdown_tx.subscribe();
    let mut deadline_rx = shutdown_tx.subscribe();
    tokio::spawn(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    let serve = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = graceful_rx.wait_for(|signalled| *signalled).await;
    });
    // WithGracefulShutdown 是 IntoFuture 不是 Future，包一层 async 才能进 select!
    let mut serve = std::pin::pin!(async move { serve.await });

    // 优雅排空必须有硬上限：SSE 长连接（搜索/缓存/调试共 6 个端点）不会自然
    // 结束，等它们就是把进程挂到客户端断开或被 SIGKILL；挂住期间批量任务还在写。
    // 信号后最多留 10 秒给在途普通请求，超时直接退出。
    const GRACEFUL_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    let drain_deadline = async move {
        let _ = deadline_rx.wait_for(|signalled| *signalled).await;
        tokio::time::sleep(GRACEFUL_DRAIN_TIMEOUT).await;
    };

    tokio::select! {
        result = &mut serve => {
            result?;
            tracing::info!("server stopped gracefully");
        }        _ = drain_deadline => {
            tracing::warn!(
                "优雅关闭超时（{} 秒），强制退出（仍有长连接未结束）",
                GRACEFUL_DRAIN_TIMEOUT.as_secs()
            );
        }
    }
    Ok(())
}

/// WebDAV 残留物清扫周期：上传临时文件最长保留 1 小时，6 小时扫一次足够
/// 及时收敛，又不会让大目录成为常驻负担。
const WEBDAV_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// 闲时正文预取：每 60 秒检查一次「周期已过 + 入站空闲」；条件满足才跑一轮。
/// 一轮内部仍有章级间隔与活动检查，用户回来会立刻中止。
fn spawn_shelf_prefetch_loop(
    state: AppState,
    interval: std::time::Duration,
    settings: crate::service::shelf_prefetch_service::ShelfPrefetchSettings,
) {
    tokio::spawn(async move {
        let mut last_round: Option<std::time::Instant> = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if let Some(last) = last_round {
                if last.elapsed() < interval {
                    continue;
                }
            }
            if !state.inbound_activity.idle_for(settings.idle_threshold) {
                continue;
            }
            match state.user_service.list_user_namespaces().await {
                Ok(namespaces) => {
                    for user_ns in namespaces {
                        match state
                            .shelf_prefetch_service
                            .run_round(&user_ns, settings)
                            .await
                        {
                            Ok(summary) if !summary.is_empty() => tracing::info!(
                                user_ns = %user_ns,
                                books = summary.books,
                                fetched = summary.fetched,
                                refreshed = summary.refreshed,
                                changed = summary.changed,
                                failed = summary.failed,
                                "闲时正文预取完成"
                            ),
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(%error, user_ns = %user_ns, "闲时正文预取失败");
                            }
                        }
                    }
                }
                Err(error) => tracing::warn!(%error, "闲时正文预取：读取账号失败"),
            }
            last_round = Some(std::time::Instant::now());
        }
    });
}

/// 启动一次性清扫并挂上周期任务；目录不存在时清扫函数直接返回。
fn spawn_webdav_sweeper(storage_dir: &str) {
    let root = std::path::Path::new(storage_dir).join("webdav");
    tokio::spawn(async move {
        crate::api::handlers::sweep_webdav_upload_artifacts(&root).await;
        let mut ticker = tokio::time::interval(WEBDAV_SWEEP_INTERVAL);
        // 错过整点（休眠/调度延迟）后按原节奏补齐，不在恢复瞬间连扫多次
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // interval 的第一次 tick 立即返回；启动清扫已在上面同步跑过，跳过它
        ticker.tick().await;
        loop {
            ticker.tick().await;
            crate::api::handlers::sweep_webdav_upload_artifacts(&root).await;
        }
    });
}

/// 书架目录自动更新：最近一轮结束后再等 `interval`，只刷新「上次检查时间」
/// 超过同一周期的网络书。启动后最多等 1 分钟先扫一轮（只命中过期书，不是
/// 全量回源），让重启后的首屏不用等满一个周期。
fn spawn_shelf_toc_auto_updater(state: AppState, interval: std::time::Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(interval.min(std::time::Duration::from_secs(60))).await;
        loop {
            let cutoff = crate::util::time::now_ts() - interval.as_secs() as i64;
            match state.user_service.list_user_namespaces().await {
                Ok(namespaces) => {
                    for user_ns in namespaces {
                        match state
                            .shelf_toc_service
                            .refresh_books_if_idle(&user_ns, Some(cutoff))
                            .await
                        {
                            Some(Ok(summary)) if summary.requested > 0 => tracing::info!(
                                user_ns = %user_ns,
                                requested = summary.requested,
                                updated = summary.updated,
                                unchanged = summary.unchanged,
                                failed = summary.failed,
                                skipped = summary.skipped,
                                "书架目录自动更新完成"
                            ),
                            Some(Ok(_)) => {}
                            Some(Err(error)) => {
                                tracing::warn!(%error, user_ns = %user_ns, "书架目录自动更新失败");
                            }
                            None => {
                                tracing::debug!(user_ns = %user_ns, "书架目录自动更新跳过：已有更新在跑");
                            }
                        }
                    }
                }
                Err(error) => tracing::warn!(%error, "书架目录自动更新：读取账号失败"),
            }
            tokio::time::sleep(interval).await;
        }
    });
}

/// 组装全部服务与共享状态。
///
/// 与 `run()` 拆开是为了让集成测试能直接起一套真实的路由，而不必复制一份
/// 装配逻辑——复制出来的那份迟早会和这里漂移。
pub async fn build_state(cfg: AppConfig) -> anyhow::Result<AppState> {
    // TLS 进程级兜底：reqwest 0.13 的 rustls-no-provider 下，未预配置的
    // Client::new()/builder().build() 找不到进程默认 provider 会直接 panic。
    // 正式出站 client 都在 builder 上预配置（crawler::tls），这里装 ring 为
    // 进程默认，兜住任何遗漏路径与直接使用 reqwest::Client::new() 的代码。
    crate::crawler::tls::ensure_default_crypto_provider();

    // 出站守卫策略：默认拦截私网（安全优先）。自托管单用户、书源/模型服务在
    // 局域网的场景可显式设 ALLOW_PRIVATE_NETWORK=true 整体放行，或用
    // PRIVATE_NETWORK_WHITELIST 精确放行（名单为空时一律拦截，见 url_guard 文档）。
    let allow_private = cfg.allow_private_network;
    url_guard::set_allow_private_network(allow_private);
    let whitelist = url_guard::parse_private_whitelist(&cfg.private_network_whitelist)
        .map_err(anyhow::Error::msg)?;
    url_guard::set_private_network_whitelist(whitelist);
    tracing::info!(
        "outbound policy: allow_private_network={allow_private}, whitelist_entries={}",
        url_guard::private_whitelist_len()
    );
    if !allow_private && url_guard::private_whitelist_len() == 0 {
        tracing::info!(
            "私网出站全部拦截（默认安全策略）；书源/模型服务在局域网时，请配置 \
             PRIVATE_NETWORK_WHITELIST 精确放行，或设 ALLOW_PRIVATE_NETWORK=true 整体放行"
        );
    }

    let storage_fs = StorageFs::new(&cfg.storage_dir, &cfg.assets_dir);
    storage_fs.ensure().await?;
    tracing::info!("storage ready: dir={}", cfg.storage_dir);

    let jwt_secret = resolve_jwt_secret(Some(&cfg.jwt_secret), &cfg.storage_dir).await?;

    let pool = db::init_pool(&cfg.database_url).await?;
    let repo = db::repo::BookSourceRepo::new(pool.clone());
    let book_repo = db::repo::BookRepo::new(pool.clone());
    let shelf_repo = db::repo::ShelfBookRepo::new(pool.clone());
    let chapters_repo = db::chapters_repo::ChaptersRepo::new(pool.clone());
    let read_stats_chapters = chapters_repo.clone();

    let http = HttpClient::new(cfg.request_timeout_secs, None)?;
    // 书源 JS 的 java.ajax 等内部请求与主抓取共用同一超时口径
    crate::parser::js::set_js_http_timeout(cfg.request_timeout_secs);
    let parser = RuleEngine::new()?;
    let chapter_content_service = Arc::new(ChapterContentService::from_pool(
        pool.clone(),
        cfg.content_revalidate_ttl_secs,
    ));
    tracing::info!("core services initialized (db/http/rule engine/content pool)");

    // 图片管道与书源抓取共用同一个 HttpClient（同一套出站守卫与代理配置）
    let image_service = Arc::new(ImageService::new(
        http.clone(),
        &cfg.storage_dir,
        cfg.cache_cover_limit_bytes,
    ));
    let book_service = Arc::new(
        BookService::new(
            http,
            parser,
            chapter_content_service.clone(),
            &cfg.storage_dir,
            book_repo,
            shelf_repo,
            chapters_repo,
        )
        .with_user_book_limit(cfg.user_book_limit)
        .with_user_local_book_limit(cfg.user_local_book_limit)
        .with_review_cache(cfg.review_cache_ttl_secs, cfg.review_cache_user_limit_bytes),
    );
    let book_source_service = Arc::new(BookSourceService::new(repo));
    let inbound_activity = crate::util::activity::ActivityTracker::new();
    let shelf_toc_service = Arc::new(crate::service::shelf_toc_service::ShelfTocService::new(
        book_service.clone(),
        book_source_service.clone(),
    ));
    let shelf_prefetch_service = Arc::new(
        crate::service::shelf_prefetch_service::ShelfPrefetchService::new(
            book_service.clone(),
            book_source_service.clone(),
            inbound_activity.clone(),
        ),
    );
    let local_txt_book_service = Arc::new(LocalTxtBookService::new(&cfg.storage_dir));
    let local_epub_book_service = Arc::new(LocalEpubBookService::new(&cfg.storage_dir));
    let book_export_service =
        Arc::new(crate::service::book_export_service::BookExportService::new(
            chapter_content_service.clone(),
            local_txt_book_service.clone(),
            local_epub_book_service.clone(),
        ));
    let json_document_service = Arc::new(JsonDocumentService::new(pool.clone()));
    let user_service = Arc::new(UserService::new(
        cfg.clone(),
        pool.clone(),
        jwt_secret.clone(),
    ));
    // 唯一账号的建号与 ADMIN_PASSWORD 强制重置都在这里完成
    user_service.bootstrap_admin().await?;
    let read_stats_service = Arc::new(crate::service::read_stats_service::ReadStatsService::new(
        db::read_stats_repo::ReadStatsRepo::new(pool.clone()),
        json_document_service.as_ref().clone(),
        read_stats_chapters,
    ));
    // 回填旧 userdata（已读章节/累计时长）；幂等，失败只记 warn，不阻塞启动
    if let Err(error) = read_stats_service.backfill_all().await {
        tracing::warn!(%error, "阅读统计历史回填失败，将在下次启动重试");
    }
    let book_group_service = Arc::new(BookGroupService::new(
        crate::storage::db::repo::BookGroupRepo::new(pool.clone()),
    ));
    let ai_book_service = Arc::new(AiBookService::new(pool.clone(), &cfg.storage_dir));
    // 后端 AI 模型配置只来自环境变量（AI_TEXT_* / AI_IMAGE_* / AI_SPEECH_*），
    // 不落库、不下发；config::load() 已先加载 .env
    let ai_model_config = crate::model::ai_model::AiModelConfig::from_env();
    {
        // 启动时汇报各模型就绪状态：env 配了但没生效时（工作目录不对、
        // 二进制没更新）从这行就能看出来，不用等前端报「未配置」
        let ready = |enabled: bool, base_url: &str, model: &str| -> String {
            if enabled && !base_url.trim().is_empty() && !model.trim().is_empty() {
                format!("已启用（{}）", model)
            } else if enabled {
                "已启用但缺 BASE_URL/MODEL".to_string()
            } else {
                "未配置".to_string()
            }
        };
        tracing::info!(
            "AI 模型配置：文本={}，图片={}，语音={}",
            ready(
                ai_model_config.text.enabled,
                &ai_model_config.text.base_url,
                &ai_model_config.text.model
            ),
            ready(
                ai_model_config.image.enabled,
                &ai_model_config.image.base_url,
                &ai_model_config.image.model
            ),
            ready(
                ai_model_config.speech.enabled,
                &ai_model_config.speech.base_url,
                &ai_model_config.speech.model
            ),
        );
    }
    let ai_model_service = Arc::new(AiModelService::new(ai_model_config));
    let agent_sidecar_service = Arc::new(AgentSidecarService::new(
        book_service.clone(),
        book_source_service.clone(),
        local_txt_book_service.clone(),
        local_epub_book_service.clone(),
        ai_book_service.clone(),
        ai_model_service.clone(),
        &cfg.agent_sidecar_command,
        &cfg.agent_sidecar_uv,
        cfg.agent_sidecar_enabled,
        cfg.agent_sidecar_chapter_timeout_secs,
        cfg.agent_sidecar_model_budget_secs,
        &cfg.assets_dir,
    ));
    let probe_service = agent_sidecar_service.clone();
    tokio::spawn(async move {
        probe_service.probe().await;
    });

    let task_outbound = cfg.task_outbound_concurrency as usize;
    let task_service = Arc::new(
        crate::service::task_service::TaskService::new().with_outbound_limit(task_outbound),
    );
    let tts_service = Arc::new(crate::service::tts_service::TtsService::new(
        book_service.clone(),
        book_source_service.clone(),
        local_txt_book_service.clone(),
        local_epub_book_service.clone(),
        agent_sidecar_service.clone(),
        ai_model_service.clone(),
        task_service.clone(),
        &cfg.storage_dir,
    ));
    let bookmark_repo = db::repo::BookmarkRepo::new(pool.clone());
    let replace_rule_repo = db::repo::ReplaceRuleRepo::new(pool.clone());
    let webdav_backup_service = Arc::new(
        crate::service::webdav_backup_service::WebdavBackupService::new(
            book_service.clone(),
            book_source_service.clone(),
            book_group_service.clone(),
            bookmark_repo.clone(),
            replace_rule_repo.clone(),
        ),
    );
    Ok(AppState {
        config: cfg,
        image_service,
        auth: AuthState::new(pool.clone(), jwt_secret),
        book_service,
        book_source_service,
        shelf_toc_service,
        shelf_prefetch_service,
        inbound_activity,
        book_export_service,
        user_service,
        book_group_service,
        local_txt_book_service,
        local_epub_book_service,
        chapter_content_service,
        chapter_diff_service: Arc::new(
            crate::service::chapter_diff_service::ChapterDiffService::new(),
        ),
        json_document_service,
        read_stats_service,
        bookmark_repo,
        replace_rule_repo,
        chapter_title_override_repo: db::repo::ChapterTitleOverrideRepo::new(pool.clone()),
        ai_book_service,
        ai_model_service,
        agent_sidecar_service,
        tts_service,
        task_service,
        sse_ticket_service: Arc::new(crate::service::sse_ticket_service::SseTicketService::new()),
        webdav_backup_service,
    })
}

/// 等待优雅停机信号：SIGINT（Ctrl+C）或 SIGTERM（容器编排下发）。
///
/// 收到信号后停止接收新连接，等已有请求处理完再退出，
/// 避免部署/重启时粗暴掐断正在进行的请求。
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received, draining in-flight requests");
}
