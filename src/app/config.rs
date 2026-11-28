use serde::{Deserialize, Deserializer};

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    pub server_host: String,
    pub server_port: u16,
    pub database_url: String,
    pub storage_dir: String,
    pub web_root: String,
    pub assets_dir: String,
    pub log_level: String,
    pub request_timeout_secs: u64,
    /// 入站请求处理超时（秒），默认 120。
    ///
    /// 覆盖公开/可选/需登录三组 `/reader3` 接口与 `/health`：handler 在该时长
    /// 内没有产出响应就返回 HTTP 408 与统一 JSON 错误体（见
    /// `api/inbound_guard.rs`）。SSE 端点在 handler 返回流式响应后即脱离
    /// 超时约束，WebDAV 协议端点与大上传路由豁免（后者用
    /// `inbound_upload_timeout_secs`）。`0` 按配置笔误处理，回落默认值。
    pub inbound_request_timeout_secs: u64,
    /// 大上传路由的入站处理超时（秒），默认 900。
    ///
    /// 只作用于 TXT/EPUB 导入、资源上传、批量导入书源等大请求体路由：
    /// 100MB 级请求体在慢速链路上光接收就可能远超常规接口的 120 秒。
    /// `0` 按配置笔误处理，回落默认值。
    pub inbound_upload_timeout_secs: u64,
    /// 需登录接口的并发处理上限，默认 256；`0` 表示不限制。
    ///
    /// 超出上限的请求在层内排队等待（不拒绝），排队时间计入请求超时——
    /// 排不上的请求最终以 408 收场而不是无限堆积。只作用于需登录组，
    /// 上传路由与大上传体量不受它约束。
    pub inbound_max_concurrency: usize,
    /// JWT 签名密钥。留空时启动阶段生成随机密钥并持久化到
    /// `<STORAGE_DIR>/jwt_secret`；多实例部署必须显式配置同一个值。
    #[serde(deserialize_with = "deserialize_scalar_string")]
    pub jwt_secret: String,
    /// Access Token 有效期（秒），默认 6 小时。
    ///
    /// Access Token 是短寿命的 HS256 JWT；到期后由前端用 Refresh Token
    /// 换新，用户不会感知到固定时长的重新登录。
    pub access_token_ttl_secs: u64,
    /// Refresh Token 有效期（秒），默认 7 天，按滑动续期计算：
    /// 每次换取都会签发新令牌并重新计时，闲置超过该时长才失效。
    pub refresh_token_ttl_secs: u64,
    /// 会话 Cookie 的 `Secure` 属性三态开关：`auto`（默认）/ `true` / `false`。
    ///
    /// `auto` 按请求 Host 判定：`localhost` / `127.0.0.1` / `[::1]` 不加
    /// `Secure`（本地开发走 HTTP），其余一律加。HTTP + 非回环主机的部署
    /// 应改 HTTPS，或显式设 `false`（不推荐，Cookie 可被明文链路截获）。
    #[serde(deserialize_with = "deserialize_scalar_string")]
    pub cookie_secure: String,
    /// 会话 Cookie 的 `Path` 属性，默认 `/reader3`。
    ///
    /// 必须匹配**浏览器实际访问 API 的路径前缀**。根路径部署保持默认值；
    /// 前端以 `VITE_BASE_PATH=/read/` 构建、反向代理又剥掉 `/read/` 前缀时，
    /// 浏览器会请求 `/read/reader3/...`，这里必须同步设为 `/read/reader3`，
    /// 否则浏览器不会回传会话 Cookie，表现为「登录成功但接口全 401」。
    /// 末尾斜杠会被忽略（`/read/reader3/` 等价于 `/read/reader3`）。
    pub cookie_path: String,
    /// 唯一账号的用户名，首次启动建号时使用；建号后修改不会再改已有数据。
    pub admin_username: String,
    /// 唯一账号的密码。非空时**每次启动都会强制写入**（覆盖现有密码），
    /// 因此它也是「忘记密码」的找回通道；留空则首次启动随机生成并打印到日志。
    pub admin_password: String,
    /// 全局书架上限，`0` 表示不限制。
    pub user_book_limit: u32,
    /// 全局本地上传上限，`0` 表示不限制。
    pub user_local_book_limit: u32,
    /// 书架目录自动更新周期（秒），默认 6 小时；`0` 关闭。
    ///
    /// 后台每隔该周期扫一次全部账号的书架，只刷新「上次检查时间」超过周期的
    /// 网络书（本地书跳过）。上游异常、空目录或目录未抓全时保留旧目录，
    /// 不因一次抖动把书架目录清空。手动「更新目录」不受该值影响。
    pub shelf_auto_update_interval_secs: u64,
    /// 闲时正文预取周期（秒），默认 1 小时；`0` 关闭。
    ///
    /// 后台在入站请求空闲 `SHELF_PREFETCH_IDLE_SECS` 后跑一轮，每轮只取少量
    /// 章节并强制请求间隔，优先最近阅读的书。只补缓存与检查上游修改，不删正文。
    pub shelf_prefetch_interval_secs: u64,
    /// 入站请求空闲多少秒后允许开始一轮正文预取，默认 600。
    pub shelf_prefetch_idle_secs: u64,
    /// 每轮最多请求的章节数，默认 6。
    pub shelf_prefetch_chapters_per_round: u32,
    /// 每轮最多涉及的书数，默认 3（最近阅读的书固定优先）。
    pub shelf_prefetch_books_per_round: u32,
    /// 预取章与章之间的强制间隔（毫秒），默认 3000。
    pub shelf_prefetch_request_interval_ms: u64,
    /// 已缓存正文超过该时长才回源检查上游修改（秒），默认 7 天。
    pub shelf_prefetch_revalidate_ttl_secs: u64,
    /// 任务工作器（搜索/预下载等）的全局出站并发上限，默认 32；`0` 按默认值处理。
    ///
    /// 任务跑在后台 tokio task 里，不经过入站并发层；多个任务叠加时用一个
    /// 全局信号量兜住上游连接数，避免 8 任务 × 每任务 8 路把书源打爆。
    pub task_outbound_concurrency: u32,
    /// 正文回源间隔（秒），默认 24 小时。
    ///
    /// 读取某章时，如果距离上次回源尝试已经超过这个时长，就回源一次；
    /// 回源失败继续返回缓存内容。设为 `0` 表示只在显式强刷时回源。
    /// 正文历史严格保留，不按容量淘汰。
    pub content_revalidate_ttl_secs: u64,
    /// 封面缓存目录的容量上限（字节）；`0` 表示不限制。
    pub cache_cover_limit_bytes: u64,
    /// 评论缓存的有效期（秒），默认 7 天；`0` 表示不过期。
    ///
    /// 评论是**会变的第三方数据**（新评论、点赞数、热度排序都在动），
    /// 因此这里保留时间过期，与正文缓存的「只靠容量回收」不同。
    pub review_cache_ttl_secs: u64,
    /// 评论缓存容量上限（字节）；`0` 表示不限制。
    pub review_cache_user_limit_bytes: u64,
    /// 出站请求是否允许访问私网/环回/链路本地地址。
    ///
    /// 默认 `false`（安全优先）：公网暴露的部署开箱即不会被打成内网探测代理
    /// （读取云元数据、扫内网端口）。自托管单用户场景下局域网书源、本地书源服务
    /// （如 `http://192.168.x.x:9999`）、本地模型服务属正常用法，可显式设为 `true`
    /// 整体放行，或保持 `false` 并用 `PRIVATE_NETWORK_WHITELIST` 精确放行。
    pub allow_private_network: bool,
    /// 私网白名单（逗号分隔），仅在 `ALLOW_PRIVATE_NETWORK=false` 时生效。
    ///
    /// 条目可以是 IP（`192.168.100.99`）、网段（`192.168.100.0/24`）或域名
    /// （`nas.lan`），都可带端口（`192.168.100.99:9999`——带端口时目标端口也须一致）。
    /// **名单为空时一律拦截**（不与 `ALLOW_PRIVATE_NETWORK=true` 等同）；名单非空时
    /// 只有命中的目标可以出站，其余私网/环回地址一律拦截。
    pub private_network_whitelist: String,
    /// 允许跨域访问的来源列表（逗号分隔，如 `https://a.example,https://b.example`）。
    ///
    /// 留空表示**仅同源**：不发送任何 CORS 响应头，浏览器同源策略自然生效。
    /// 前端与后端同域部署（`WEB_ROOT` 静态托管）时无需配置。
    pub cors_allowed_origins: String,
    /// 豁免登录失败限速（开发与测试环境用）。
    ///
    /// 设为 `true` 时跳过用户名维度与 IP 维度的登录失败封禁。生产部署**不应**开启。
    pub rate_limit_disabled: bool,
    /// 登录限速的受信代理列表（逗号分隔，IP 或 CIDR）。
    ///
    /// 生产部署挂在 nginx/Caddy/Docker NAT 后时，所有请求的对端地址都是代理
    /// IP——攻击者错 5 次会把全体访问者封 6 小时。配置后仅当对端命中受信
    /// 列表时才解析 `X-Forwarded-For` 还原真实客户端地址（从右往左第一个
    /// 非受信地址；格式非法或全受信回退 socket 地址）。**留空（默认）不信任
    /// 任何代理头**，一律按 socket 地址记账。条目只认 IP / CIDR（如
    /// `172.17.0.1, 172.17.0.0/16`），见 `util::client_ip`。
    pub trusted_proxies: String,
    /// 是否启用 Python agent sidecar（AI 资料的编排与生成）。
    ///
    /// 启用后 AI 资料更新由后端拉起 `AGENT_SIDECAR_COMMAND` 指定的 Python
    /// 进程完成；宿主机需要 Python ≥3.11（生产 Docker 镜像已内置）。
    /// 关闭后 AI 资料更新接口返回明确错误，不影响其他功能。
    pub agent_sidecar_enabled: bool,
    /// sidecar 启动命令（按空白切分程序与参数，支持双引号包裹含空格的路径）。
    ///
    /// 默认 `python -m agent_sidecar`，进程工作目录为 `sidecar/`。Windows 上
    /// `python` 可能命中 Microsoft Store 的占位符，建议配置 Python 绝对路径，
    /// 如 `C:\Python313\python.exe -m agent_sidecar`。
    pub agent_sidecar_command: String,
    /// 单章处理超时（秒），默认 1800。
    ///
    /// 算式：sidecar 一章最多 5 轮 chat（sidecar loop.py 的 MAX_ROUNDS），
    /// 模型客户端总预算默认 1500s（5 × 300s，重试与退避不越过 deadline；
    /// 实际值以 `agent_sidecar_model_budget_secs` 为准）；预算耗尽后最坏还有
    /// 一次在途尝试（connect 10s + write 30s + read 150s = 190s）≈ 1690s，
    /// 取 1800s 留余量——让 sidecar 以真实原因（模型 401/超时/预算耗尽）
    /// 收场，而不是被看门狗截成一句「章节处理超时」。调大模型预算时
    /// 本项也应同步放大，否则看门狗会先于预算耗尽截断任务。
    pub agent_sidecar_chapter_timeout_secs: u64,
    /// sidecar 内模型调用的总预算（秒），默认 1500（5 轮 × 300s）。
    ///
    /// 同一 run 帧内的所有 chat/images 调用共享这条预算（sidecar
    /// model_client.py 的 TOTAL_BUDGET_SECS），重试与退避都不能越过；
    /// 与单章看门狗 `agent_sidecar_chapter_timeout_secs` 对齐（后者留 300s
    /// 余量）。spawn sidecar 时经 `AGENT_SIDECAR_MODEL_BUDGET_SECS` 环境变量
    /// 下发。`0` 按配置笔误处理，回落默认值。
    pub agent_sidecar_model_budget_secs: u64,
    /// uv 二进制的显式路径。
    ///
    /// 非空时用它管理 sidecar 依赖（`uv run --project sidecar ...` 自动建
    /// `sidecar/.venv` 并安装 `pyproject.toml` 里钉死的版本）；留空时探测 PATH
    /// 里的 `uv`；都没有则降级为 `AGENT_SIDECAR_COMMAND`（需宿主机预装依赖）。
    pub agent_sidecar_uv: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_host: "127.0.0.1".to_string(),
            server_port: 8080,
            database_url: "sqlite:storage/reader.db?mode=rwc".to_string(),
            storage_dir: "storage".to_string(),
            web_root: "frontend/dist".to_string(),
            assets_dir: "storage/assets".to_string(),
            log_level: "info".to_string(),
            request_timeout_secs: 15,
            inbound_request_timeout_secs: 120,
            inbound_upload_timeout_secs: 900,
            inbound_max_concurrency: 256,
            jwt_secret: String::new(),
            access_token_ttl_secs: 6 * 3600,
            refresh_token_ttl_secs: 7 * 24 * 3600,
            cookie_secure: "auto".to_string(),
            cookie_path: "/reader3".to_string(),
            admin_username: "admin".to_string(),
            admin_password: String::new(),
            user_book_limit: 2000,
            user_local_book_limit: 0,
            shelf_auto_update_interval_secs: 6 * 3600,
            shelf_prefetch_interval_secs: 3600,
            shelf_prefetch_idle_secs: 600,
            shelf_prefetch_chapters_per_round: 6,
            shelf_prefetch_books_per_round: 3,
            shelf_prefetch_request_interval_ms: 3000,
            shelf_prefetch_revalidate_ttl_secs: 7 * 24 * 3600,
            task_outbound_concurrency: 32,
            content_revalidate_ttl_secs: 24 * 3600,
            cache_cover_limit_bytes: 256 * 1024 * 1024,
            review_cache_ttl_secs: 7 * 24 * 3600,
            review_cache_user_limit_bytes: 64 * 1024 * 1024,
            allow_private_network: false,
            private_network_whitelist: String::new(),
            cors_allowed_origins: String::new(),
            rate_limit_disabled: false,
            trusted_proxies: String::new(),
            agent_sidecar_enabled: true,
            agent_sidecar_command: "python -m agent_sidecar".to_string(),
            agent_sidecar_chapter_timeout_secs: 1800,
            agent_sidecar_model_budget_secs: 1500,
            agent_sidecar_uv: String::new(),
        }
    }
}

pub fn load() -> anyhow::Result<AppConfig> {
    // dotenvy 遇到解析不了的行会**中断加载**——之前的变量生效、之后的全丢，
    // 且这类问题有默认值兜底很难察觉。失败必须告警（含逗号等特殊字符的
    // 值要用双引号包裹），不能 .ok() 吞掉。
    // 注意这里不能用 tracing：本函数在 tracing subscriber 安装之前运行，
    // warn! 会被静默丢弃，只能走 eprintln!。
    if let Err(error) = dotenvy::dotenv() {
        eprintln!(
            "WARN .env 加载中断：{error}。该行之后的变量全部未生效——含逗号/空格等特殊字符的值请用双引号包裹"
        );
    }
    let defaults = AppConfig::default();
    let cfg = config::Config::builder()
        .set_default("server_host", defaults.server_host)?
        .set_default("server_port", defaults.server_port as i64)?
        .set_default("database_url", defaults.database_url)?
        .set_default("storage_dir", defaults.storage_dir)?
        .set_default("web_root", defaults.web_root)?
        .set_default("assets_dir", defaults.assets_dir)?
        .set_default("log_level", defaults.log_level)?
        .set_default("request_timeout_secs", defaults.request_timeout_secs as i64)?
        .set_default(
            "inbound_request_timeout_secs",
            defaults.inbound_request_timeout_secs as i64,
        )?
        .set_default(
            "inbound_upload_timeout_secs",
            defaults.inbound_upload_timeout_secs as i64,
        )?
        .set_default(
            "inbound_max_concurrency",
            defaults.inbound_max_concurrency as i64,
        )?
        .set_default("jwt_secret", defaults.jwt_secret)?
        .set_default(
            "access_token_ttl_secs",
            defaults.access_token_ttl_secs as i64,
        )?
        .set_default(
            "refresh_token_ttl_secs",
            defaults.refresh_token_ttl_secs as i64,
        )?
        .set_default("cookie_secure", defaults.cookie_secure)?
        .set_default("cookie_path", defaults.cookie_path)?
        .set_default("admin_username", defaults.admin_username)?
        .set_default("admin_password", defaults.admin_password)?
        .set_default("user_book_limit", defaults.user_book_limit as i64)?
        .set_default(
            "user_local_book_limit",
            defaults.user_local_book_limit as i64,
        )?
        .set_default(
            "shelf_auto_update_interval_secs",
            defaults.shelf_auto_update_interval_secs as i64,
        )?
        .set_default(
            "shelf_prefetch_interval_secs",
            defaults.shelf_prefetch_interval_secs as i64,
        )?
        .set_default(
            "shelf_prefetch_idle_secs",
            defaults.shelf_prefetch_idle_secs as i64,
        )?
        .set_default(
            "shelf_prefetch_chapters_per_round",
            defaults.shelf_prefetch_chapters_per_round as i64,
        )?
        .set_default(
            "shelf_prefetch_books_per_round",
            defaults.shelf_prefetch_books_per_round as i64,
        )?
        .set_default(
            "shelf_prefetch_request_interval_ms",
            defaults.shelf_prefetch_request_interval_ms as i64,
        )?
        .set_default(
            "shelf_prefetch_revalidate_ttl_secs",
            defaults.shelf_prefetch_revalidate_ttl_secs as i64,
        )?
        .set_default(
            "task_outbound_concurrency",
            defaults.task_outbound_concurrency as i64,
        )?
        .set_default(
            "content_revalidate_ttl_secs",
            defaults.content_revalidate_ttl_secs as i64,
        )?
        .set_default(
            "cache_cover_limit_bytes",
            defaults.cache_cover_limit_bytes as i64,
        )?
        .set_default(
            "review_cache_ttl_secs",
            defaults.review_cache_ttl_secs as i64,
        )?
        .set_default(
            "review_cache_user_limit_bytes",
            defaults.review_cache_user_limit_bytes as i64,
        )?
        .set_default("allow_private_network", defaults.allow_private_network)?
        .set_default(
            "private_network_whitelist",
            defaults.private_network_whitelist,
        )?
        .set_default("cors_allowed_origins", defaults.cors_allowed_origins)?
        .set_default("rate_limit_disabled", defaults.rate_limit_disabled)?
        .set_default("trusted_proxies", defaults.trusted_proxies)?
        .set_default("agent_sidecar_enabled", defaults.agent_sidecar_enabled)?
        .set_default("agent_sidecar_command", defaults.agent_sidecar_command)?
        .set_default(
            "agent_sidecar_chapter_timeout_secs",
            defaults.agent_sidecar_chapter_timeout_secs as i64,
        )?
        .set_default(
            "agent_sidecar_model_budget_secs",
            defaults.agent_sidecar_model_budget_secs as i64,
        )?
        .set_default("agent_sidecar_uv", defaults.agent_sidecar_uv)?
        .add_source(config::Environment::default().try_parsing(true))
        .build()?;
    let mut cfg: AppConfig = cfg.try_deserialize()?;
    normalize_token_ttls(&mut cfg);
    normalize_inbound_timeouts(&mut cfg);
    normalize_agent_sidecar_budget(&mut cfg);
    normalize_cookie_secure(&mut cfg)?;
    normalize_cookie_path(&mut cfg)?;
    // TRUSTED_PROXIES 解析失败必须启动告警并按空列表生效（最保守：
    // 不信任任何代理头），不能静默吞掉——否则「配错了」与「没配」不可区分。
    if let Err(error) = crate::util::client_ip::parse_trusted_proxies(&cfg.trusted_proxies) {
        eprintln!("WARN TRUSTED_PROXIES 配置无效（{error}），已忽略，登录限速按直连地址记账");
        cfg.trusted_proxies = String::new();
    }
    Ok(cfg)
}

/// 归一令牌有效期配置。
///
/// TTL 为 0 会让令牌签发即过期，按配置笔误处理并回落到默认值。
fn normalize_token_ttls(cfg: &mut AppConfig) {
    let defaults = AppConfig::default();
    if cfg.access_token_ttl_secs == 0 {
        eprintln!(
            "WARN ACCESS_TOKEN_TTL_SECS 不能为 0，回落到默认 {} 秒",
            defaults.access_token_ttl_secs
        );
        cfg.access_token_ttl_secs = defaults.access_token_ttl_secs;
    }
    if cfg.refresh_token_ttl_secs == 0 {
        eprintln!(
            "WARN REFRESH_TOKEN_TTL_SECS 不能为 0，回落到默认 {} 秒",
            defaults.refresh_token_ttl_secs
        );
        cfg.refresh_token_ttl_secs = defaults.refresh_token_ttl_secs;
    }
}

/// 归一入站超时配置。
///
/// 超时设为 0 会让覆盖范围内的所有请求立即 408，按配置笔误处理并回落
/// 到默认值（与 `normalize_token_ttls` 对 0 TTL 的口径一致）。
/// `inbound_max_concurrency` 的 0 是合法的「不限制」，不在此归一。
fn normalize_inbound_timeouts(cfg: &mut AppConfig) {
    let defaults = AppConfig::default();
    if cfg.inbound_request_timeout_secs == 0 {
        eprintln!(
            "WARN INBOUND_REQUEST_TIMEOUT_SECS 不能为 0，回落到默认 {} 秒",
            defaults.inbound_request_timeout_secs
        );
        cfg.inbound_request_timeout_secs = defaults.inbound_request_timeout_secs;
    }
    if cfg.inbound_upload_timeout_secs == 0 {
        eprintln!(
            "WARN INBOUND_UPLOAD_TIMEOUT_SECS 不能为 0，回落到默认 {} 秒",
            defaults.inbound_upload_timeout_secs
        );
        cfg.inbound_upload_timeout_secs = defaults.inbound_upload_timeout_secs;
    }
}

/// 归一 sidecar 模型总预算配置。
///
/// 预算为 0 会让 sidecar 首次模型调用即报「预算耗尽」，按配置笔误处理并
/// 回落默认值（与 `normalize_inbound_timeouts` 对 0 超时的口径一致）；
/// 非数字值经 `Environment::try_parsing` 反序列化失败、启动报错，与其他
/// 数值型配置项的口径一致。
fn normalize_agent_sidecar_budget(cfg: &mut AppConfig) {
    let defaults = AppConfig::default();
    if cfg.agent_sidecar_model_budget_secs == 0 {
        eprintln!(
            "WARN AGENT_SIDECAR_MODEL_BUDGET_SECS 不能为 0，回落到默认 {} 秒",
            defaults.agent_sidecar_model_budget_secs
        );
        cfg.agent_sidecar_model_budget_secs = defaults.agent_sidecar_model_budget_secs;
    }
}

/// 归一 `COOKIE_SECURE`：大小写宽容；非法值让启动失败。
///
/// `Secure` 属性直接影响登录会话能否建立（HTTP + 非回环主机下带 Secure
/// 的 Cookie 会被浏览器拒收），配置笔误静默回退比启动报错更难排查，
/// 因此这里不像 `TRUSTED_PROXIES` 那样降级告警，而是直接失败。
fn normalize_cookie_secure(cfg: &mut AppConfig) -> anyhow::Result<()> {
    let raw = cfg.cookie_secure.trim().to_ascii_lowercase();
    match raw.as_str() {
        "auto" | "true" | "false" => {
            cfg.cookie_secure = raw;
            Ok(())
        }
        other => anyhow::bail!("COOKIE_SECURE 只接受 auto/true/false，当前值: {other}"),
    }
}

/// 归一 `COOKIE_PATH`：必须是绝对路径，去掉末尾斜杠；非法值让启动失败。
///
/// Cookie 的 `Path` 与实际 API 前缀不匹配时，浏览器不会回传会话 Cookie
/// （登录接口 200、后续接口全 401），静默回退比启动报错更难排查，因此
/// 与 `COOKIE_SECURE` 一样直接失败。
fn normalize_cookie_path(cfg: &mut AppConfig) -> anyhow::Result<()> {
    let trimmed = cfg.cookie_path.trim();
    if trimmed.is_empty() {
        anyhow::bail!("COOKIE_PATH 不能为空；根路径部署用 /reader3，子路径部署用 /<前缀>/reader3");
    }
    if !trimmed.starts_with('/') {
        anyhow::bail!("COOKIE_PATH 必须以 / 开头，当前值: {trimmed}");
    }
    // `;` 会截断 Set-Cookie 属性；`,` `"` `\` 与空白/控制字符属于非法或易被
    // 改写的字符；`?`/`#` 不可能出现在请求路径里（写了也永远匹配不上）。
    if trimmed.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, ';' | ',' | '"' | '\\' | '?' | '#')
    }) {
        anyhow::bail!("COOKIE_PATH 含非法字符，当前值: {trimmed}");
    }
    // 末尾斜杠不影响匹配（`/reader3/` 与 `/reader3` 等价），统一去掉；根路径保留 `/`
    cfg.cookie_path = if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    };
    Ok(())
}

/// 标量读取时容忍布尔/数字（统一转字符串）。
///
/// `config` 的 `try_parsing` 会把 `COOKIE_SECURE=true` 解析成布尔、
/// `JWT_SECRET=123456789` 解析成整数，直接反序列化到 `String` 会启动失败
/// ——而 `true`/`false` 恰是 `COOKIE_SECURE` 的合法值，纯数字串也常出现在
/// 随机生成的密钥里，这是个很容易踩的坑。
fn deserialize_scalar_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Scalar {
        Text(String),
        Boolean(bool),
        Integer(i64),
        Float(f64),
    }

    Ok(match Scalar::deserialize(deserializer)? {
        Scalar::Text(value) => value,
        Scalar::Boolean(value) => value.to_string(),
        Scalar::Integer(value) => value.to_string(),
        Scalar::Float(value) => value.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_secure_normalizes_case_and_whitespace() {
        for (raw, expected) in [
            ("auto", "auto"),
            (" AUTO ", "auto"),
            ("True", "true"),
            ("FALSE", "false"),
        ] {
            let mut cfg = AppConfig {
                cookie_secure: raw.to_string(),
                ..Default::default()
            };
            normalize_cookie_secure(&mut cfg).unwrap();
            assert_eq!(cfg.cookie_secure, expected, "{raw} 应归一为 {expected}");
        }
    }

    #[test]
    fn cookie_secure_rejects_unknown_values() {
        // Secure 属性影响会话能否建立，笔误必须让启动失败而不是静默回退
        let mut cfg = AppConfig {
            cookie_secure: "yes".to_string(),
            ..Default::default()
        };
        assert!(normalize_cookie_secure(&mut cfg).is_err());
    }

    #[test]
    fn cookie_path_defaults_to_reader3() {
        // 默认值写进了 AGENTS.md 与 docs/guide/configuration.md，改动需同步文档
        assert_eq!(AppConfig::default().cookie_path, "/reader3");
    }

    #[test]
    fn cookie_path_normalizes_whitespace_and_trailing_slash() {
        for (raw, expected) in [
            ("/reader3", "/reader3"),
            (" /read/reader3/ ", "/read/reader3"),
            ("/", "/"),
        ] {
            let mut cfg = AppConfig {
                cookie_path: raw.to_string(),
                ..Default::default()
            };
            normalize_cookie_path(&mut cfg).unwrap();
            assert_eq!(cfg.cookie_path, expected, "{raw:?} 应归一为 {expected}");
        }
    }

    #[test]
    fn cookie_path_rejects_invalid_values() {
        // 路径错了会话 Cookie 就永远不回传，必须启动失败而不是静默回退
        for raw in [
            "",
            "   ",
            "reader3",
            "/read/reader3; Path=/",
            "/read reader3",
            "/read/reader3,foo",
            "/read/reader3?x=1",
        ] {
            let mut cfg = AppConfig {
                cookie_path: raw.to_string(),
                ..Default::default()
            };
            assert!(normalize_cookie_path(&mut cfg).is_err(), "{raw:?} 应被拒绝");
        }
    }

    #[test]
    fn agent_sidecar_model_budget_defaults_match_documentation() {
        // 默认值写进了 AGENTS.md 与 docs/guide/configuration.md，改动需同步文档
        let cfg = AppConfig::default();
        assert_eq!(cfg.agent_sidecar_model_budget_secs, 1500);
        assert_eq!(cfg.agent_sidecar_chapter_timeout_secs, 1800);
    }

    #[test]
    fn agent_sidecar_model_budget_zero_falls_back_to_default() {
        // 0 预算 = sidecar 首次模型调用即「预算耗尽」，按笔误回落默认值
        let mut cfg = AppConfig {
            agent_sidecar_model_budget_secs: 0,
            ..Default::default()
        };
        normalize_agent_sidecar_budget(&mut cfg);
        assert_eq!(
            cfg.agent_sidecar_model_budget_secs,
            AppConfig::default().agent_sidecar_model_budget_secs
        );
    }

    #[test]
    fn agent_sidecar_model_budget_positive_value_is_kept() {
        let mut cfg = AppConfig {
            agent_sidecar_model_budget_secs: 2400,
            ..Default::default()
        };
        normalize_agent_sidecar_budget(&mut cfg);
        assert_eq!(cfg.agent_sidecar_model_budget_secs, 2400);
    }

    #[test]
    fn inbound_guard_defaults_match_documentation() {
        // 默认值写进了 AGENTS.md 与 docs/guide/configuration.md，改动需同步文档
        let cfg = AppConfig::default();
        assert_eq!(cfg.inbound_request_timeout_secs, 120);
        assert_eq!(cfg.inbound_upload_timeout_secs, 900);
        assert_eq!(cfg.inbound_max_concurrency, 256);
    }

    #[test]
    fn inbound_zero_timeouts_fall_back_to_defaults() {
        // 0 超时 = 覆盖范围内所有请求立即 408，按笔误回落默认值；
        // 并发上限的 0 是合法的「不限制」，不能被归一掉
        let mut cfg = AppConfig {
            inbound_request_timeout_secs: 0,
            inbound_upload_timeout_secs: 0,
            inbound_max_concurrency: 0,
            ..Default::default()
        };
        normalize_inbound_timeouts(&mut cfg);
        let defaults = AppConfig::default();
        assert_eq!(
            cfg.inbound_request_timeout_secs,
            defaults.inbound_request_timeout_secs
        );
        assert_eq!(
            cfg.inbound_upload_timeout_secs,
            defaults.inbound_upload_timeout_secs
        );
        assert_eq!(cfg.inbound_max_concurrency, 0, "0 并发上限应保留（不限制）");
    }

    #[test]
    fn inbound_non_numeric_values_fail_deserialization_loudly() {
        // 环境变量经 Environment::try_parsing 解析：数字串变整数，非数字串
        // 保持字符串并让类型化反序列化失败（load() 返回 Err → 启动失败）。
        // 这里用 set_override 直接构造同样的 Value 形态验证该路径确实报错，
        // 不会静默吞掉笔误。
        #[derive(Deserialize)]
        struct InboundOnly {
            inbound_request_timeout_secs: u64,
            inbound_max_concurrency: usize,
        }
        for bad in ["abc", "12x", "-1"] {
            let err = config::Config::builder()
                .set_override("inbound_request_timeout_secs", bad)
                .unwrap()
                .build()
                .unwrap()
                .try_deserialize::<InboundOnly>();
            assert!(err.is_err(), "非数字值 {bad} 应让反序列化失败");
        }
        let ok = config::Config::builder()
            .set_override("inbound_request_timeout_secs", "300")
            .unwrap()
            .set_override("inbound_max_concurrency", "512")
            .unwrap()
            .build()
            .unwrap()
            .try_deserialize::<InboundOnly>()
            .unwrap();
        assert_eq!(ok.inbound_request_timeout_secs, 300);
        assert_eq!(ok.inbound_max_concurrency, 512);
    }
}
