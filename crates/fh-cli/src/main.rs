//! `fh` — командная строка freehand-rs.
//!
//! W0: `doctor`, `plan`. W1: `-p` и `--json`. W2: сессии, undo, импорт.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine;
use clap::{Parser, Subcommand};
use fh_core::{AgentConfig, ImageInput, SeqEvent, ShellExecutor};
use fh_i18n::{tr, Lang};
use fh_providers::ChatClient;
use fh_shell::ShellConfig;
use fh_store::{McpServer, SnapshotError, Store, Workspace};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "fh",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct Cli {
    /// Язык интерфейса: ru или en (по умолчанию ru)
    #[arg(long, global = true, value_name = "ru|en")]
    lang: Option<String>,

    /// Показать справку
    #[arg(short = 'h', long = "help")]
    help: bool,

    /// Показать версию
    #[arg(short = 'V', long = "version")]
    version: bool,

    /// Задача без интерактивного интерфейса
    #[arg(short = 'p', long = "print", value_name = "ЗАДАЧА")]
    task: Option<String>,

    /// Машинный вывод: одно событие JSON на строку
    #[arg(long = "json")]
    json: bool,

    /// Провайдер (W1: openai-chat)
    #[arg(long = "provider", default_value = "openai-chat")]
    provider: String,

    /// Корень OpenAI Chat-совместимого API, включая /v1
    #[arg(long = "api-base")]
    api_base: Option<String>,

    /// Модель
    #[arg(long = "model")]
    model: Option<String>,

    /// Изображение к задаче (можно несколько)
    #[arg(long = "image", value_name = "PATH")]
    image: Vec<PathBuf>,

    /// Имя переменной окружения с ключом (по умолчанию OPENAI_API_KEY)
    #[arg(long = "api-key-env")]
    api_key_env: Option<String>,

    /// Максимум ходов
    #[arg(long = "max-turns", default_value_t = 1000)]
    max_turns: u32,

    /// Окно контекста модели в токенах (для шкалы TUI)
    #[arg(long = "context-window")]
    context_window: Option<u64>,

    /// Предел стоимости прогона в долларах
    #[arg(long = "max-cost")]
    max_cost: Option<f64>,

    /// Запретить исполнение команд
    #[arg(long = "no-shell")]
    no_shell: bool,

    /// Не исполнять команды, только показать, что было бы выполнено
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Рабочий каталог (по умолчанию текущий)
    #[arg(long = "cwd")]
    cwd: Option<PathBuf>,

    /// Продолжить сессию по идентификатору (или префиксу)
    #[arg(long = "session", alias = "resume")]
    session: Option<String>,

    /// Продолжить последнюю сессию этого каталога
    #[arg(short = 'c', long = "continue")]
    cont: bool,

    /// Ответвить открытую сессию: новая копия, оригинал не меняется
    #[arg(long = "fork")]
    fork: bool,

    /// Уровень reasoning: none, low, medium, high, xhigh, max
    #[arg(long = "effort", value_name = "LEVEL")]
    effort: Option<String>,

    /// Не создавать сессию: транскрипт во временном файле
    #[arg(long = "no-session")]
    no_session: bool,

    /// Без цвета (как NO_COLOR)
    #[arg(long = "no-color")]
    no_color: bool,

    /// ASCII-символы вместо рамок
    #[arg(long = "ascii")]
    ascii: bool,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand, Debug, Clone)]
enum Cmd {
    /// Проверить окружение: оболочки, каталог данных, кодировку
    Doctor,
    /// Показать волны порта и их статус
    Plan,
    /// Модели из models.json/default-model.json
    Models {
        /// Спросить /models у провайдеров и показать новые модели
        #[arg(long)]
        sync: bool,
    },
    /// Состояние: модель, провайдер, каталог, доверие, MCP
    Status,
    /// Skills, которые видит модель в этой папке
    Skills,
    /// Расход токенов по сессиям
    Stats {
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
    /// Сохранить API-ключ провайдера в ~/.freehand-rs/auth.json
    Login {
        /// Идентификатор провайдера из models.json
        provider: String,
        /// API-ключ
        #[arg(long)]
        api_key: String,
    },
    /// Удалить сохранённый API-ключ
    Logout {
        /// Идентификатор провайдера
        provider: String,
    },
    /// Живая проверка провайдера крошечным запросом
    Check,
    /// Показать запросы и ответы сессии
    Trace {
        /// Идентификатор или его префикс (по умолчанию последняя)
        id: Option<String>,
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
    /// Обновить исходники и собрать release
    Update {
        /// Только проверить, есть ли новые коммиты
        #[arg(long)]
        check: bool,
    },
    /// Очистить старые временные файлы и корзину
    Gc {
        /// Только показать, ничего не удаляя
        #[arg(long)]
        dry_run: bool,
    },
    /// MCP-серверы из mcp.json
    Mcp {
        /// Действие
        #[command(subcommand)]
        action: McpCmd,
    },
    /// Сессии: список, показ, импорт копии Python-сессии
    Sessions {
        /// Действие
        #[command(subcommand)]
        action: SessionsCmd,
    },
    /// Отменить последний ход
    Undo {
        /// Сессия (по умолчанию — последняя для текущего каталога)
        #[arg(long)]
        session: Option<String>,
        /// Перезаписать файлы, изменённые после хода
        #[arg(long)]
        force: bool,
        /// Показать чекпоинты, ничего не меняя
        #[arg(long)]
        list: bool,
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum McpCmd {
    /// Список серверов из mcp.json
    List,
    /// Инструменты сервера; с именем — схема одного инструмента
    Tools {
        /// Имя сервера
        server: String,
        /// Имя инструмента
        tool: Option<String>,
    },
    /// Ресурсы сервера
    Resources { server: String },
    /// Промпты сервера
    Prompts { server: String },
    /// Прочитать ресурс
    Read { server: String, uri: String },
    /// Получить промпт
    Prompt {
        server: String,
        name: String,
        arguments: Option<String>,
    },
    /// Вызвать инструмент сервера
    Call {
        /// Имя сервера
        server: String,
        /// Имя инструмента
        tool: String,
        /// JSON-аргументы
        arguments: Option<String>,
    },
    /// Добавить сервер в mcp.json
    Add {
        /// Имя сервера
        name: String,
        /// URL Streamable HTTP
        #[arg(long)]
        url: Option<String>,
        /// Команда stdio-сервера (всё после --)
        #[arg(last = true)]
        command: Vec<String>,
        /// Держать stdio-сервер живым между вызовами
        #[arg(long)]
        persistent: bool,
    },
    /// Демон stdio-сервера (служебная команда)
    #[command(name = "_daemon", hide = true)]
    Daemon {
        /// Имя сервера
        name: String,
    },
    /// Удалить сервер из mcp.json
    Remove {
        /// Имя сервера
        name: String,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum SessionsCmd {
    /// Список сессий
    List {
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
    /// Показать сессию и последние сообщения
    Show {
        /// Идентификатор или его префикс
        id: String,
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
    /// Импортировать копию Python-сессии
    Import {
        /// Идентификатор или его префикс
        id: String,
        /// Каталог данных Python-версии (по умолчанию ~/.freehand)
        #[arg(long)]
        from: Option<PathBuf>,
        /// Машинный вывод
        #[arg(long)]
        json: bool,
    },
    /// Экспортировать сессию в Markdown
    Export {
        /// Идентификатор или его префикс
        id: String,
        /// Файл (по умолчанию stdout)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Удалить сессию
    Remove {
        /// Идентификатор или его префикс
        id: String,
        /// Подтвердить удаление
        #[arg(long)]
        yes: bool,
    },
}

/// Имя, которым запустили программу: `free` из установщика или `fh` из репозитория.
///
/// Оба бинаря собираются из этого файла, поэтому имя берётся из argv[0], а не из
/// константы: справка и версия должны называть ту команду, которую набрал человек.
fn prog() -> &'static str {
    static NAME: OnceLock<&'static str> = OnceLock::new();
    NAME.get_or_init(|| {
        let stem = std::env::args_os()
            .next()
            .map(PathBuf::from)
            .and_then(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
            })
            .unwrap_or_default();
        if stem == "free" {
            "free"
        } else {
            "fh"
        }
    })
}

pub fn main() {
    // PowerShell закрывает канал на `| Select-Object -First N`: println! на Windows
    // паникует с EPIPE. Это не ошибка программы, поэтому такую панику гасим.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !info.to_string().contains("failed printing to stdout") {
            default_hook(info);
        }
    }));
    if let Err(payload) = std::panic::catch_unwind(run) {
        let text = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
            .unwrap_or_default();
        if !text.contains("failed printing to stdout") {
            std::process::exit(101);
        }
    }
}

fn run() {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(_) => {
            eprintln!("Ошибка в аргументах командной строки.");
            eprintln!("Справка: {} --help", prog());
            std::process::exit(2);
        }
    };

    let lang = cli
        .lang
        .as_deref()
        .and_then(Lang::from_tag)
        .unwrap_or_else(Lang::from_env);

    if cli.version {
        println!("{} {}", prog(), fh_core::VERSION);
        return;
    }
    if cli.help {
        print_help(lang);
        return;
    }
    if cli.command.is_none() && cli.task.is_none() {
        // Интерактивный режим только в настоящем терминале: в конвейере — справка.
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            let code = run_tui(&cli, lang);
            std::process::exit(code);
        }
        print_help(lang);
        return;
    }

    match (&cli.command, &cli.task) {
        (Some(Cmd::Doctor), _) => doctor(lang),
        (Some(Cmd::Plan), _) => plan(lang),
        (Some(Cmd::Models { sync }), _) => {
            std::process::exit(models_cmd(lang, *sync));
        }
        (Some(Cmd::Status), _) => status_command(lang, &cli),
        (Some(Cmd::Skills), _) => skills_command(lang, &cli),
        (Some(Cmd::Stats { json }), _) => stats_command(*json),
        (Some(Cmd::Login { provider, api_key }), _) => {
            std::process::exit(login_command(provider, api_key))
        }
        (Some(Cmd::Logout { provider }), _) => std::process::exit(logout_command(provider)),
        (Some(Cmd::Check), _) => std::process::exit(check_command(lang, &cli)),
        (Some(Cmd::Trace { id, json }), _) => {
            std::process::exit(trace_command(lang, id.as_deref(), *json))
        }
        (Some(Cmd::Gc { dry_run }), _) => std::process::exit(gc_command(*dry_run)),
        (Some(Cmd::Update { check }), _) => std::process::exit(update_command(*check)),
        (Some(Cmd::Mcp { action }), _) => {
            let code = match action {
                McpCmd::List => mcp_list(lang),
                McpCmd::Add {
                    name,
                    url,
                    command,
                    persistent,
                } => mcp_add(name, url.as_deref(), command, *persistent),
                McpCmd::Remove { name } => mcp_remove(name),
                McpCmd::Daemon { name } => daemon_serve(name),
                McpCmd::Tools { server, tool } => mcp_tools(server, tool.as_deref()),
                McpCmd::Resources { server } => mcp_resources(server),
                McpCmd::Prompts { server } => mcp_prompts(server),
                McpCmd::Read { server, uri } => mcp_read(server, uri),
                McpCmd::Prompt {
                    server,
                    name,
                    arguments,
                } => mcp_prompt(server, name, arguments.as_deref()),
                McpCmd::Call {
                    server,
                    tool,
                    arguments,
                } => mcp_call(server, tool, arguments.as_deref()),
            };
            std::process::exit(code);
        }
        (Some(Cmd::Sessions { action }), _) => {
            std::process::exit(sessions_cmd(lang, action));
        }
        (
            Some(Cmd::Undo {
                session,
                force,
                list,
                json,
            }),
            _,
        ) => {
            let code = undo_cmd(lang, session.as_deref(), *force, *list, *json);
            std::process::exit(code);
        }
        (None, Some(task)) => {
            let code = run_cli(&cli, lang, task);
            std::process::exit(code);
        }
        _ => print_help(lang),
    }
}

fn print_help(lang: Lang) {
    match lang {
        Lang::Ru => {
            println!(
                "{} {} — {}",
                prog(),
                fh_core::VERSION,
                tr(lang, "app.about")
            );
            println!();
            println!("Использование:");
            println!("  {} [--lang ru|en] <команда>", prog());
            println!(
                "  {}                                 открыть интерфейс (в терминале)",
                prog()
            );
            println!(
                "  {} -p \"задача\" [--json] [--model M] [--api-base URL]",
                prog()
            );
            println!();
            println!("Команды:");
            println!("  doctor   Проверить окружение: оболочки, каталог данных, кодировку");
            println!("  plan     Показать волны порта и их статус");
            println!("  models [--sync]  Модели из models.json/default-model.json");
            println!(
                "  status   Состояние: модель, провайдер, каталог, доверие, MCP
  skills   Skills, которые видит модель
  stats [--json]  Расход токенов по сессиям
  login <provider> --api-key KEY  Сохранить ключ
  logout <provider>  Удалить ключ
  check    Живая проверка провайдера
  trace [id] [--json]  Запросы и ответы сессии
  gc [--dry-run]  Очистить старые временные файлы
  update [--check]  git pull --ff-only и release-сборка
  mcp list  MCP-серверы из mcp.json"
            );
            println!(
                "  mcp tools <сервер> [инструмент]  инструменты и схема
  mcp resources <сервер>  ресурсы
  mcp prompts <сервер>  промпты
  mcp read <сервер> <uri>  прочитать ресурс
  mcp prompt <сервер> <имя> [json]  получить промпт"
            );
            println!("  mcp call <сервер> <инструмент> '<json>'  вызвать инструмент");
            println!("  sessions list            Список сессий");
            println!("  sessions show <id>       Показать сессию и последние сообщения");
            println!(
                "  sessions import <id>     Импортировать копию Python-сессии
  sessions export <id>     Экспорт в Markdown
  sessions rm <id> --yes   Удалить сессию"
            );
            println!("  undo [--list]            Отменить последний ход");
            println!();
            println!("Опции запуска задачи:");
            println!("  -p, --print <ЗАДАЧА>    выполнить задачу без интерфейса");
            println!("      --json              одно событие JSON на строку");
            println!("      --provider <имя>    по умолчанию openai-chat");
            println!("      --api-base <URL>    корень API, включая /v1");
            println!("      --model <имя>       модель провайдера");
            println!("      --api-key-env <имя> переменная с ключом (по умолчанию OPENAI_API_KEY)");
            println!("      --image <путь>      изображение к задаче (можно несколько)");
            println!("      --max-turns <N>     предел ходов (по умолчанию 100)");
            println!("      --context-window <N> окно контекста для шкалы TUI");
            println!("      --no-shell          запретить исполнение команд");
            println!("      --dry-run           не исполнять, показать команды");
            println!("      --cwd <путь>        рабочий каталог");
            println!("      --session <id>      продолжить сессию");
            println!("  -c, --continue          продолжить последнюю сессию каталога");
            println!("      --fork              копия открытой сессии, оригинал не меняется");
            println!("      --effort <уровень>  none|low|medium|high|xhigh|max");
            println!("      --no-session        не создавать сессию");
            println!("      --no-color          без цвета (как NO_COLOR)");
            println!("      --ascii             ASCII-символы вместо рамок");
            println!();
            println!("Общие опции:");
            println!("  --lang <ru|en>   Язык интерфейса (по умолчанию ru)");
            println!("  -h, --help       Показать эту справку");
            println!("  -V, --version    Показать версию");
        }
        Lang::En => {
            println!(
                "{} {} — {}",
                prog(),
                fh_core::VERSION,
                tr(lang, "app.about")
            );
            println!();
            println!("Usage:");
            println!("  {} [--lang ru|en] <command>", prog());
            println!(
                "  {}                                 open the interface (in a terminal)",
                prog()
            );
            println!(
                "  {} -p \"task\" [--json] [--model M] [--api-base URL]",
                prog()
            );
            println!();
            println!("Commands:");
            println!("  doctor   Check the environment: shells, data directory, encoding");
            println!("  plan     Show the port waves and their status");
            println!("  models [--sync]  Models from models.json/default-model.json");
            println!(
                "  status   Model, provider, folder, trust, MCP
  skills   Skills the model sees here
  stats [--json]  Token use per session
  login <provider> --api-key KEY  Save an API key
  logout <provider>  Remove a key
  check    Live provider check
  trace [id] [--json]  Session requests and replies
  gc [--dry-run]  Clean old temporary files
  update [--check]  git pull --ff-only and release build
  mcp list  MCP servers from mcp.json"
            );
            println!(
                "  mcp tools <server> [tool]  tools and schema
  mcp resources <server>  resources
  mcp prompts <server>  prompts
  mcp read <server> <uri>  read a resource
  mcp prompt <server> <name> [json]  get a prompt"
            );
            println!("  mcp call <server> <tool> '<json>'  call a tool");
            println!("  sessions list            List sessions");
            println!("  sessions show <id>       Show a session and its last messages");
            println!(
                "  sessions import <id>     Import a copy of a Python session\n  sessions export <id>     Export as Markdown\n  sessions rm <id> --yes   Delete a session"
            );
            println!("  undo [--list]            Undo the last turn");
            println!();
            println!("Task options:");
            println!("  -p, --print <TASK>     run a task headless");
            println!("      --json             one JSON event per line");
            println!("      --provider <name>  openai-chat by default");
            println!("      --api-base <URL>   API root including /v1");
            println!("      --model <name>     provider model");
            println!("      --api-key-env <n>  env var with the key (default OPENAI_API_KEY)");
            println!("      --image <path>     image attached to the task (repeatable)");
            println!("      --max-turns <N>    turn limit (default 100)");
            println!("      --context-window <N> context window for the TUI scale");
            println!("      --no-shell         forbid command execution");
            println!("      --dry-run          do not execute, show commands");
            println!("      --cwd <path>       working directory");
            println!("      --session <id>     continue a session");
            println!("  -c, --continue         continue the last session of this folder");
            println!("      --fork             fork the open session; the original stays");
            println!("      --effort <level>   none|low|medium|high|xhigh|max");
            println!("      --no-session       do not create a session");
            println!("      --no-color         no color (like NO_COLOR)");
            println!("      --ascii            ASCII glyphs instead of box drawing");
            println!();
            println!("General:");
            println!("  --lang <ru|en>   Interface language (default ru)");
            println!("  -h, --help       Show this help");
            println!("  -V, --version    Show the version");
        }
    }
}

fn mark(ok: bool) -> &'static str {
    if ok {
        "[+]"
    } else {
        "[-]"
    }
}

fn load_image(path: &Path) -> Result<ImageInput, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if bytes.len() > 4_000_000 {
        return Err(format!("{}: больше 4 МБ", path.display()));
    }
    let mime = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => return Err(format!("{}: нужен png/jpg/webp/gif", path.display())),
    };
    Ok(ImageInput {
        mime: mime.to_string(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

fn expand_env(value: &str) -> String {
    let marker = format!("{}{}", '$', '{');
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find(&marker) {
        out.push_str(&rest[..start]);
        let after = &rest[start + marker.len()..];
        if let Some(end) = after.find('}') {
            let name = &after[..end];
            out.push_str(&std::env::var(name).unwrap_or_default());
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn find_mcp(server: &str) -> Result<McpServer, String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let workspace = Workspace::discover(&cwd);
    workspace
        .mcp
        .into_iter()
        .find(|item| item.name == server)
        .ok_or_else(|| format!("MCP-сервер не найден: {server}"))
}

/// Собрать все инструменты сервера: `tools/list` листается по `nextCursor`.
///
/// Как в оригинале: до 50 страниц, повторный курсор считается концом.
/// Путь к списку серверов: `mcp.json` в текущем каталоге.
fn mcp_config_path() -> std::path::PathBuf {
    std::env::current_dir().unwrap_or_default().join("mcp.json")
}

/// Записать список серверов обратно в `mcp.json`.
fn mcp_save(path: &std::path::Path, root: &Value) -> i32 {
    let text = match serde_json::to_string_pretty(root) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("mcp.json: {err}");
            return 1;
        }
    };
    match fh_store::atomic_write(path, text.as_bytes()) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

/// Добавить сервер в `mcp.json` (как `freehand mcp add`).
fn mcp_add(name: &str, url: Option<&str>, command: &[String], persistent: bool) -> i32 {
    mcp_add_at(&mcp_config_path(), name, url, command, persistent)
}

/// Добавить сервер в указанный файл (тестируется без смены cwd).
fn mcp_add_at(
    path: &std::path::Path,
    name: &str,
    url: Option<&str>,
    command: &[String],
    persistent: bool,
) -> i32 {
    let mut entry = match (url, command.split_first()) {
        (Some(url), _) => json!({ "url": url }),
        (None, Some((program, rest))) => json!({ "command": program, "args": rest }),
        (None, None) => {
            eprintln!("нужен --url URL или команда после --");
            return 2;
        }
    };
    let mut root: Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({ "mcpServers": {} }));
    if !root.get("mcpServers").is_some_and(Value::is_object) {
        root["mcpServers"] = json!({});
    }
    if persistent {
        entry["persistent"] = json!(true);
    }
    root["mcpServers"][name] = entry;
    let code = mcp_save(path, &root);
    if code == 0 {
        println!("{name} добавлен в {}", path.display());
    }
    code
}

/// Удалить сервер из `mcp.json` (как `freehand mcp remove`).
fn mcp_remove(name: &str) -> i32 {
    mcp_remove_at(&mcp_config_path(), name)
}

/// Удалить сервер из указанного файла (тестируется без смены cwd).
fn mcp_remove_at(path: &std::path::Path, name: &str) -> i32 {
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("mcp.json не найден");
        return 1;
    };
    let mut root: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("mcp.json: {err}");
            return 1;
        }
    };
    let removed = root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(name))
        .is_some();
    if !removed {
        eprintln!("MCP-сервер не найден: {name}");
        return 1;
    }
    let code = mcp_save(path, &root);
    if code == 0 {
        println!("{name} удалён из {}", path.display());
    }
    code
}

fn mcp_tools_list(server: &McpServer) -> Result<Value, String> {
    let mut tools: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for _ in 0..50 {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let value = if server.command.is_some() {
            mcp_stdio_request(server, "tools/list", params)?
        } else {
            mcp_request(server, "tools/list", params)?
        };
        if let Some(items) = value["result"]["tools"].as_array() {
            tools.extend(items.iter().cloned());
        }
        match value["result"]["nextCursor"].as_str() {
            Some(next) if !next.is_empty() && seen.insert(next.to_string()) => {
                cursor = Some(next.to_string());
            }
            _ => break,
        }
    }
    Ok(json!({ "result": { "tools": tools } }))
}

/// Разобрать тело ответа MCP: обычный JSON или SSE с (многострочным) `data:`.
///
/// Ответ выбирается по идентификатору запроса, уведомления игнорируются.
fn parse_mcp_body(text: &str, id: Option<u64>) -> Result<Value, String> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed).map_err(|err| format!("MCP JSON: {err}"));
    }
    let mut payload = String::new();
    let mut messages: Vec<Value> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            payload.push_str(rest);
            payload.push('\n');
            if let Ok(value) = serde_json::from_str::<Value>(payload.trim()) {
                messages.push(value);
                payload.clear();
            }
            continue;
        }
        if line.trim().is_empty() {
            payload.clear();
        }
    }
    if messages.is_empty() {
        return serde_json::from_str(text.trim()).map_err(|err| format!("MCP JSON: {err}"));
    }
    if let Some(id) = id {
        if let Some(found) = messages
            .iter()
            .find(|value| value.get("id").and_then(Value::as_u64) == Some(id))
        {
            return Ok(found.clone());
        }
    }
    messages
        .iter()
        .rev()
        .find(|value| value.get("result").is_some() || value.get("error").is_some())
        .cloned()
        .or_else(|| messages.last().cloned())
        .ok_or_else(|| "MCP: пустой ответ".to_string())
}

/// Таймаут stdio-сервера: молчащий сервер не должен вешать команду.
const MCP_STDIO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Версия протокола MCP, объявляемая серверу (как в оригинале).
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// Идентификатор сессии, выданный сервером в ответ на `initialize`.
static MCP_SESSION: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();

fn mcp_session() -> &'static std::sync::Mutex<Option<String>> {
    MCP_SESSION.get_or_init(|| std::sync::Mutex::new(None))
}

fn mcp_send(
    server: &McpServer,
    method: &str,
    params: Value,
    id: Option<u64>,
) -> Result<Value, String> {
    let url = server
        .url
        .as_deref()
        .ok_or_else(|| "поддерживаются только HTTP MCP-серверы (url)".to_string())?;
    let mut headers = HeaderMap::new();
    headers.insert(
        reqwest::header::ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );
    headers.insert(
        HeaderName::from_static("mcp-protocol-version"),
        HeaderValue::from_static(MCP_PROTOCOL_VERSION),
    );
    for (key, value) in &server.headers {
        let name = HeaderName::from_bytes(key.as_bytes())
            .map_err(|err| format!("MCP header {key}: {err}"))?;
        let value = HeaderValue::from_str(&expand_env(value))
            .map_err(|err| format!("MCP header {key}: {err}"))?;
        headers.insert(name, value);
    }
    // Сессия, выданная сервером в `initialize`: без неё HTTP-серверы,
    // требующие сессию, отвечают 400 на каждый следующий запрос.
    if let Some(session) = mcp_session().lock().ok().and_then(|guard| guard.clone()) {
        if let Ok(value) = HeaderValue::from_str(&session) {
            headers.insert(HeaderName::from_static("mcp-session-id"), value);
        }
    }
    let mut body = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    });
    if let Some(id) = id {
        body["id"] = json!(id);
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|err| err.to_string())?;
    let response = client
        .post(url)
        .headers(headers)
        .json(&body)
        .send()
        .map_err(|err| format!("MCP {method}: {err}"))?;
    let status = response.status();
    if let Some(session) = response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
    {
        if let Ok(mut guard) = mcp_session().lock() {
            *guard = Some(session.to_string());
        }
    }
    let text = response.text().map_err(|err| err.to_string())?;
    if !status.is_success() {
        return Err(format!("MCP {method}: HTTP {status}: {text}"));
    }
    // Уведомление не ждёт ответа: тело может быть пустым.
    if id.is_none() {
        return Ok(Value::Null);
    }
    let value = parse_mcp_body(&text, id)?;
    if let Some(error) = value.get("error") {
        return Err(format!("MCP {method}: {error}"));
    }
    Ok(value)
}

/// Запрос с идентификатором 1 (как раньше).
fn mcp_request(server: &McpServer, method: &str, params: Value) -> Result<Value, String> {
    mcp_send(server, method, params, Some(1))
}

/// Уведомление: без идентификатора, ответ не читается.
fn mcp_notify(server: &McpServer, method: &str) -> Result<(), String> {
    mcp_send(server, method, json!({}), None).map(|_| ())
}

fn mcp_stdio_request(server: &McpServer, method: &str, params: Value) -> Result<Value, String> {
    // persistent: сервер живёт в демоне, вызов идёт по loopback.
    if server.persistent {
        return daemon_request(server, method, params);
    }
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let command = server
        .command
        .as_deref()
        .ok_or_else(|| "MCP: нет command".to_string())?;
    let mut child = Command::new(command)
        .args(&server.args)
        // ${VAR} подставляется и в env stdio-сервера, как в заголовках HTTP.
        .envs(
            server
                .env
                .iter()
                .map(|(key, value)| (key.clone(), expand_env(value))),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("MCP stdio spawn {command}: {err}"))?;
    let mut stdin = child.stdin.take().ok_or_else(|| "MCP: stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "MCP: stdout".to_string())?;
    let mut reader = BufReader::new(stdout).lines();
    // Сторожевой таймер: молчащий сервер не должен вешать команду навсегда.
    let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pid = child.id();
    {
        let timed_out = std::sync::Arc::clone(&timed_out);
        let done = std::sync::Arc::clone(&done);
        std::thread::spawn(move || {
            for _ in 0..MCP_STDIO_TIMEOUT.as_secs() {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if done.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
            }
            if !done.load(std::sync::atomic::Ordering::Relaxed) {
                timed_out.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = std::process::Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .output();
            }
        });
    }
    let mut stderr = child.stderr.take();

    let send = |stdin: &mut std::process::ChildStdin, value: &Value| -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(|err| err.to_string())?;
        writeln!(stdin, "{text}").map_err(|err| err.to_string())?;
        stdin.flush().map_err(|err| err.to_string())
    };
    let read_id = |reader: &mut std::io::Lines<BufReader<std::process::ChildStdout>>,
                   id: u64|
     -> Result<Value, String> {
        loop {
            let Some(line) = reader.next() else {
                return Err("MCP stdio: поток закрыт".to_string());
            };
            let line = line.map_err(|err| err.to_string())?;
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = value.get("error") {
                    return Err(format!("MCP {method}: {error}"));
                }
                return Ok(value);
            }
        }
    };

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "fh", "version": fh_core::VERSION }
            }
        }),
    )?;
    read_id(&mut reader, 1)?;
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )?;
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params }),
    )?;
    let value = read_id(&mut reader, 2);
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = child.kill();
    let _ = child.wait();
    // Диагностика сервера: последние 40 строк stderr прикладываем к ошибке.
    let said = stderr.take().map_or_else(String::new, |mut pipe| {
        use std::io::Read;
        let mut text = String::new();
        let _ = pipe.read_to_string(&mut text);
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(40)..].join("\n")
    });
    match value {
        Ok(value) => Ok(value),
        Err(_) if timed_out.load(std::sync::atomic::Ordering::Relaxed) => Err(format!(
            "MCP {method}: сервер не ответил за {} с",
            MCP_STDIO_TIMEOUT.as_secs()
        )),
        Err(err) if said.trim().is_empty() => Err(err),
        Err(err) => Err(format!("{err}; it said: {}", said.trim())),
    }
}

fn mcp_initialize(server: &McpServer) -> Result<(), String> {
    mcp_request(
        server,
        "initialize",
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "fh", "version": fh_core::VERSION }
        }),
    )?;
    mcp_notify(server, "notifications/initialized")?;
    Ok(())
}

fn mcp_read(name: &str, uri: &str) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let value = match if server.command.is_some() {
        mcp_stdio_request(&server, "resources/read", json!({"uri": uri}))
    } else {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
        mcp_request(&server, "resources/read", json!({"uri": uri}))
    } {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    if let Some(contents) = value["result"]["contents"].as_array() {
        for item in contents {
            if let Some(text) = item["text"].as_str() {
                println!("{text}");
            } else {
                println!("{}", serde_json::to_string_pretty(item).unwrap_or_default());
            }
        }
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value["result"]).unwrap_or_default()
        );
    }
    0
}

fn mcp_prompt(name: &str, prompt: &str, arguments: Option<&str>) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    // - читает JSON-аргументы из stdin, как в оригинале.
    let from_stdin = match arguments {
        Some("-") => {
            use std::io::Read;
            let mut text = String::new();
            if let Err(err) = std::io::stdin().read_to_string(&mut text) {
                eprintln!("stdin: {err}");
                return 1;
            }
            Some(text)
        }
        _ => None,
    };
    let arguments: Value = match from_stdin.as_deref().or(arguments) {
        Some(text) => match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => {
                eprintln!("аргументы не JSON: {err}");
                return 1;
            }
        },
        None => json!({}),
    };
    let value = match if server.command.is_some() {
        mcp_stdio_request(
            &server,
            "prompts/get",
            json!({"name": prompt, "arguments": arguments}),
        )
    } else {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
        mcp_request(
            &server,
            "prompts/get",
            json!({"name": prompt, "arguments": arguments}),
        )
    } {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    if let Some(messages) = value["result"]["messages"].as_array() {
        for item in messages {
            let role = item["role"].as_str().unwrap_or("?");
            let text = item["content"]["text"].as_str().unwrap_or("");
            println!("{role}: {text}");
        }
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value["result"]).unwrap_or_default()
        );
    }
    0
}

fn mcp_resources(name: &str) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let value = match if server.command.is_some() {
        mcp_stdio_request(&server, "resources/list", json!({}))
    } else {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
        mcp_request(&server, "resources/list", json!({}))
    } {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let Some(items) = value["result"]["resources"].as_array() else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value["result"]).unwrap_or_default()
        );
        return 0;
    };
    for item in items {
        println!(
            "{}\t{}",
            item["uri"].as_str().unwrap_or("?"),
            item["name"]
                .as_str()
                .or_else(|| item["description"].as_str())
                .unwrap_or("")
        );
    }
    0
}

fn mcp_prompts(name: &str) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let value = match if server.command.is_some() {
        mcp_stdio_request(&server, "prompts/list", json!({}))
    } else {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
        mcp_request(&server, "prompts/list", json!({}))
    } {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let Some(items) = value["result"]["prompts"].as_array() else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value["result"]).unwrap_or_default()
        );
        return 0;
    };
    for item in items {
        println!(
            "{}\t{}",
            item["name"].as_str().unwrap_or("?"),
            item["description"].as_str().unwrap_or("")
        );
    }
    0
}

fn mcp_tools(name: &str, tool: Option<&str>) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    if server.command.is_none() {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
    }
    let value = match mcp_tools_list(&server) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let tools = value["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(tool) = tool {
        match tools.iter().find(|item| item["name"] == tool) {
            // Как в оригинале: имя, описание и схема аргументов по отдельности.
            Some(item) => {
                println!("{}", item["name"].as_str().unwrap_or("?"));
                if let Some(description) = item["description"].as_str() {
                    println!("{description}");
                }
                println!("Input schema:");
                println!(
                    "{}",
                    serde_json::to_string_pretty(&item["inputSchema"]).unwrap_or_default()
                );
            }
            None => {
                eprintln!("инструмент не найден: {tool}");
                return 1;
            }
        }
        return 0;
    }
    if tools.is_empty() {
        println!("{name} offers no tools.");
        return 0;
    }
    for item in tools {
        let name = item["name"].as_str().unwrap_or("?");
        // Как в оригинале: в списке — первая строка описания, не длиннее 160 символов.
        let description = item["description"]
            .as_str()
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect::<String>();
        println!("{name}  {description}");
    }
    0
}

fn mcp_call(name: &str, tool: &str, arguments: Option<&str>) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    // - читает JSON-аргументы из stdin, как в оригинале.
    let from_stdin = match arguments {
        Some("-") => {
            use std::io::Read;
            let mut text = String::new();
            if let Err(err) = std::io::stdin().read_to_string(&mut text) {
                eprintln!("stdin: {err}");
                return 1;
            }
            Some(text)
        }
        _ => None,
    };
    let arguments: Value = match from_stdin.as_deref().or(arguments) {
        Some(text) => match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => {
                eprintln!("аргументы не JSON: {err}");
                return 1;
            }
        },
        None => json!({}),
    };
    // Аргументы обязаны быть объектом: массив или строка — ошибка с примером.
    if !arguments.is_object() {
        eprintln!("MCP: аргументы должны быть JSON-объектом, например '{{\"path\":\"/tmp\"}}'");
        return 2;
    }
    if server.command.is_none() {
        if let Err(err) = mcp_initialize(&server) {
            eprintln!("{err}");
            return 1;
        }
    }
    let value = match if server.command.is_some() {
        mcp_stdio_request(
            &server,
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    } else {
        mcp_request(
            &server,
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    } {
        Ok(value) => value,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let text = mcp_result_text(&value["result"]);
    if !text.is_empty() {
        println!("{text}");
    }
    // isError — ошибка инструмента, а не транспорта: код 1, как в оригинале.
    if value["result"]["isError"].as_bool() == Some(true) {
        return 1;
    }
    0
}

/// Расширение файла по MIME-типу: только безопасные символы, иначе in.
fn safe_ext(mime: &str) -> String {
    let subtype = mime.split('/').nth(1).unwrap_or(mime);
    let raw = subtype
        .split('+')
        .next()
        .unwrap_or(subtype)
        .split(';')
        .next()
        .unwrap_or(subtype)
        .trim()
        .to_lowercase();
    if !raw.is_empty() && raw.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        raw
    } else {
        "bin".to_string()
    }
}

/// Результат инструмента как текст: текст, медиа в файл, ресурсы (порт result_text).
fn mcp_result_text(result: &Value) -> String {
    let mut out: Vec<String> = Vec::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for part in content {
            let Some(part) = part.as_object() else {
                continue;
            };
            let kind = part.get("type").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "text" => out.push(
                    part.get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
                "image" | "audio" => {
                    use base64::Engine;
                    let data = part.get("data").and_then(Value::as_str).unwrap_or_default();
                    let mime = part
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("application/octet-stream");
                    let path = std::env::temp_dir().join(format!(
                        "{kind}-{}.{ext}",
                        out.len() + 1,
                        ext = safe_ext(mime)
                    ));
                    match base64::engine::general_purpose::STANDARD.decode(data) {
                        Ok(bytes) => match std::fs::write(&path, bytes) {
                            Ok(()) => {
                                out.push(format!("[{kind} ({mime}) saved to {}]", path.display()))
                            }
                            Err(err) => {
                                out.push(format!("[{kind} ({mime}) could not be saved: {err}]"))
                            }
                        },
                        Err(err) => {
                            out.push(format!("[{kind} ({mime}) could not be saved: {err}]"))
                        }
                    }
                }
                "resource" => {
                    let res = part.get("resource").cloned().unwrap_or(Value::Null);
                    match res.get("text").and_then(Value::as_str) {
                        Some(text) => out.push(text.to_string()),
                        None => out.push(format!(
                            "[resource {}]",
                            res.get("uri").and_then(Value::as_str).unwrap_or_default()
                        )),
                    }
                }
                "resource_link" => out.push(format!(
                    "[resource {}]",
                    part.get("uri").and_then(Value::as_str).unwrap_or_default()
                )),
                _ => out.push(serde_json::to_string(part).unwrap_or_default()),
            }
        }
    }
    if out.is_empty() {
        if let Some(structured) = result
            .get("structuredContent")
            .filter(|value| !value.is_null())
        {
            out.push(serde_json::to_string_pretty(structured).unwrap_or_default());
        }
    }
    out.join(
        "
",
    )
}

fn models_cmd(lang: Lang, sync: bool) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let workspace = Workspace::discover(&cwd);
    if workspace.providers.is_empty() {
        println!("{}", tr(lang, "models.empty"));
        return 1;
    }
    if let Some(default) = &workspace.default {
        let provider = default.provider.as_deref().unwrap_or("-");
        let model = default.model.as_deref().unwrap_or("-");
        println!("{}: {provider}/{model}", tr(lang, "models.default"));
    }
    for (provider_id, provider, model) in workspace.enabled() {
        let name = model.name.as_deref().unwrap_or(&model.id);
        let context = model
            .context_window
            .map(|window| format!("  {window} ctx"))
            .unwrap_or_default();
        println!(
            "{provider_id}/{}  {name}{context}  [{}]",
            model.id,
            provider.api.as_deref().unwrap_or("?")
        );
    }
    if sync {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build();
        let Ok(client) = client else {
            eprintln!("HTTP-клиент не создан");
            return 1;
        };
        for (provider_id, provider) in &workspace.providers {
            let Some(base) = provider.base_url.as_deref() else {
                continue;
            };
            let url = format!("{}/models", base.trim_end_matches('/'));
            let mut request = client.get(&url);
            if let Some(key) = provider.api_key.as_deref() {
                request = request.bearer_auth(key);
            }
            match request.send() {
                Ok(response) if response.status().is_success() => {
                    let value: Value = response.json().unwrap_or(Value::Null);
                    let remote: Vec<&str> = value["data"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| item["id"].as_str())
                                .collect()
                        })
                        .unwrap_or_default();
                    let local: Vec<&str> = provider.models.iter().map(|m| m.id.as_str()).collect();
                    let new: Vec<&str> = remote
                        .iter()
                        .copied()
                        .filter(|id| !local.contains(id))
                        .collect();
                    println!(
                        "sync {provider_id}: remote {}, new {}",
                        remote.len(),
                        if new.is_empty() {
                            "—".to_string()
                        } else {
                            new.join(", ")
                        }
                    );
                }
                Ok(response) => println!("sync {provider_id}: HTTP {}", response.status()),
                Err(err) => println!("sync {provider_id}: {err}"),
            }
        }
    }
    0
}

fn mcp_list(lang: Lang) -> i32 {
    let servers = mcp_servers(&mcp_config_path());
    if servers.is_empty() {
        println!("{}", tr(lang, "mcp.empty"));
        return 0;
    }
    for (name, server) in servers {
        let url = server
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match server.get("description").and_then(Value::as_str) {
            Some(description) if !description.is_empty() => {
                println!(
                    "{name}  {url}
  {description}"
                )
            }
            _ => println!("{name}  {url}"),
        }
    }
    0
}

/// Серверы из указанного mcp.json (пустая карта, если файла нет).
fn mcp_servers(path: &std::path::Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("mcpServers").cloned())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn which(cmd: &str) -> bool {
    let finder = if cfg!(windows) { "where" } else { "which" };
    Command::new(finder)
        .arg(cmd)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    Some(base.join(".freehand-rs"))
}

fn console_utf8() -> bool {
    if !cfg!(windows) {
        return true;
    }
    // `chcp` — это chcp.com, а CreateProcess ищет только .exe; поэтому через cmd.
    let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
    match Command::new(shell).args(["/c", "chcp"]).output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).contains("65001"),
        Err(_) => false,
    }
}

fn yes_no(lang: Lang, ok: bool) -> &'static str {
    if ok {
        tr(lang, "doctor.ok")
    } else {
        tr(lang, "doctor.missing")
    }
}

fn doctor(lang: Lang) {
    println!(
        "{} {} — {}",
        prog(),
        fh_core::VERSION,
        tr(lang, "doctor.title")
    );
    println!();

    let pwsh = which("pwsh");
    let powershell = which("powershell");
    println!(
        "{} {}: {}",
        mark(pwsh),
        tr(lang, "doctor.pwsh"),
        yes_no(lang, pwsh)
    );
    println!(
        "{} {}: {}",
        mark(powershell),
        tr(lang, "doctor.powershell"),
        yes_no(lang, powershell)
    );

    let dir = data_dir();
    let dir_exists = dir.as_ref().map(|p| p.exists()).unwrap_or(false);
    match &dir {
        Some(path) => println!(
            "{} {}: {} ({})",
            mark(dir_exists),
            tr(lang, "doctor.home"),
            yes_no(lang, dir_exists),
            path.display()
        ),
        None => println!(
            "{} {}: {}",
            mark(false),
            tr(lang, "doctor.home"),
            tr(lang, "doctor.missing")
        ),
    }

    let utf8 = console_utf8();
    println!(
        "{} {}: {}",
        mark(utf8),
        tr(lang, "doctor.utf8"),
        yes_no(lang, utf8)
    );

    println!();
    if !pwsh {
        println!("PowerShell 7 не найден. Исполнение команд недоступно: установите pwsh.");
    }
    if !utf8 {
        println!("Кириллица может отображаться неверно. Включите UTF-8: chcp 65001");
    }
    if !dir_exists {
        println!("Каталог данных создаётся при первом запуске задачи.");
    }
}

fn plan(lang: Lang) {
    println!("{}", tr(lang, "plan.title"));
    println!();
    // 0 — готово, 1 — в работе, 2 — не начато.
    let rows = [
        ("plan.w0", 0),
        ("plan.w1", 0),
        ("plan.w2", 0),
        ("plan.w3", 1),
        ("plan.w4", 1),
        ("plan.w5", 2),
        ("plan.w6", 2),
        ("plan.w7", 2),
        ("plan.w8", 2),
        ("plan.w9", 2),
    ];
    for (key, state) in rows {
        let status = match state {
            0 => tr(lang, "plan.status.done"),
            1 => tr(lang, "plan.status.wip"),
            _ => tr(lang, "plan.status.todo"),
        };
        println!("{}: {}", tr(lang, key), status);
    }
    println!();
    println!("{}", tr(lang, "plan.hint"));
}

fn run_tui(cli: &Cli, lang: Lang) -> i32 {
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let workspace = Workspace::discover(&cwd);
    // Последняя выбранная модель из config.json; флаг --model важнее.
    let saved_model = fh_store::Config::load().model.filter(|name| {
        workspace
            .enabled()
            .iter()
            .any(|(_, _, model)| &model.id == name)
    });
    let model_arg = cli.model.clone().or(saved_model);
    let Some(resolved) = workspace.resolve(
        model_arg.as_deref(),
        cli.api_base.as_deref(),
        cli.api_key_env.as_deref(),
    ) else {
        eprintln!("Не заданы модель и API: проверьте models.json/default-model.json или --model/--api-base.");
        return 2;
    };
    if !matches!(
        resolved.api.as_str(),
        "openai-completions"
            | "openai-chat"
            | "anthropic-messages"
            | "openai-responses"
            | "responses"
    ) {
        eprintln!(
            "Провайдер {} ({}) пока не поддержан: нужны openai-completions, anthropic-messages или openai-responses.",
            resolved.provider, resolved.api
        );
        return 2;
    }
    let api_base = resolved.base_url;
    let model = resolved.model;
    let api_key = resolved.api_key;
    let api = resolved.api;

    let store = Store::new();
    let session = match &cli.session {
        Some(prefix) => store.open(prefix),
        None => store.create(&cwd, Some(&cli.provider), Some(&model), true),
    };
    let session = match session {
        Ok(session) => session,
        Err(err) => {
            eprintln!("Не удалось открыть сессию: {err}");
            return 2;
        }
    };
    let color = !cli.no_color && std::env::var_os("NO_COLOR").is_none();
    let options = fh_tui::TuiOptions {
        lang,
        model,
        api_base,
        api,
        api_key,
        cwd,
        max_turns: cli.max_turns,
        context_window: cli.context_window.or(resolved.context_window),
        context_pinned: cli.context_window.is_some(),
        pricing: resolved.pricing,
        color,
        ascii: cli.ascii,
        session,
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("Не удалось создать runtime: {err}");
            return 5;
        }
    };
    match runtime.block_on(fh_tui::run(options)) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("Ошибка интерфейса: {err}");
            5
        }
    }
}

fn run_cli(cli: &Cli, lang: Lang, task: &str) -> i32 {
    // `-p -` читает задачу из stdin, как оригинал.
    let task = if task == "-" {
        let mut text = String::new();
        if std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).is_err() {
            eprintln!("Не удалось прочитать задачу из stdin");
            return 2;
        }
        text
    } else {
        task.to_string()
    };
    let task = task.as_str();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("Не удалось создать runtime: {err}");
            return 5;
        }
    };
    runtime.block_on(run_task_async(cli, lang, task))
}

async fn run_task_async(cli: &Cli, lang: Lang, task: &str) -> i32 {
    let mut workdir = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    // `/init`, `/review`, скилл по имени или файл `commands/NAME.md` — это сообщение.
    let trusted = fh_store::Config::load().trust == fh_store::Trust::Always;
    let expanded = fh_core::expand_command(&workdir, &fh_store::home(), trusted, &[], task);
    let task = expanded.as_deref().unwrap_or(task);
    let workspace = Workspace::discover(&workdir);
    let Some(resolved) = workspace.resolve(
        cli.model.as_deref(),
        cli.api_base.as_deref(),
        cli.api_key_env.as_deref(),
    ) else {
        eprintln!("Не заданы модель и API: проверьте models.json/default-model.json или --model/--api-base.");
        return 2;
    };
    if !matches!(
        resolved.api.as_str(),
        "openai-completions"
            | "openai-chat"
            | "anthropic-messages"
            | "openai-responses"
            | "responses"
    ) {
        eprintln!(
            "Провайдер {} ({}) пока не поддержан: нужны openai-completions, anthropic-messages или openai-responses.",
            resolved.provider, resolved.api
        );
        return 2;
    }
    let api_base = resolved.base_url;
    let model = resolved.model;
    let api_key = resolved.api_key;
    let api = resolved.api;
    let provider_name = api.clone();

    let store = Store::new();
    let mut opened: Option<fh_store::Session> = None;
    let mut initial = Vec::new();
    let mut session_dir = None;
    // `-c` продолжает последнюю сессию этого каталога.
    let mut open_prefix = cli.session.clone();
    if cli.cont && open_prefix.is_none() {
        match store.latest_for(&workdir) {
            Ok(Some(row)) => open_prefix = Some(row.id.clone()),
            Ok(None) => {
                eprintln!("В этом каталоге ещё нет сессий");
                return 2;
            }
            Err(err) => {
                eprintln!("Не удалось найти сессию: {err}");
                return 2;
            }
        }
    }
    if let Some(prefix) = &open_prefix {
        match store.open(prefix) {
            Ok(session) => {
                if cli.cwd.is_none() && !session.info().cwd.trim().is_empty() {
                    workdir = PathBuf::from(&session.info().cwd);
                }
                match session.load_messages() {
                    Ok(messages) => initial = messages,
                    Err(err) => {
                        eprintln!("Не удалось прочитать транскрипт: {err}");
                        return 2;
                    }
                }
                session_dir = Some(session.dir().to_path_buf());
                if !cli.json {
                    eprintln!("Продолжена сессия {}", session.info().id);
                }
                opened = Some(session);
            }
            Err(err) => {
                eprintln!("Не удалось открыть сессию: {err}");
                return 2;
            }
        }
    } else if !cli.no_session {
        match store.create(&workdir, Some(&cli.provider), Some(&model), false) {
            Ok(session) => {
                if !cli.json {
                    let id = session.info().id.clone();
                    let short = &id[..id.len().min(8)];
                    eprintln!("Сессия {id} (fh sessions show {short})");
                }
                session_dir = Some(session.dir().to_path_buf());
                opened = Some(session);
            }
            Err(err) => {
                eprintln!("Не удалось создать сессию: {err}");
                return 2;
            }
        }
    }

    // `--fork`: копия открытой сессии, оригинал остаётся нетронутым.
    if cli.fork {
        if let Some(session) = &opened {
            let messages = session.load_messages().unwrap_or_default();
            match store.create(&workdir, Some(&cli.provider), Some(&model), false) {
                Ok(forked) => {
                    if let Ok(text) = serde_json::to_string_pretty(&messages) {
                        let _ = std::fs::write(forked.transcript_path(), text);
                    }
                    if !cli.json {
                        eprintln!("Ответвлена сессия {}", forked.info().id);
                    }
                    session_dir = Some(forked.dir().to_path_buf());
                    opened = Some(forked);
                }
                Err(err) => {
                    eprintln!("Не удалось ответвить сессию: {err}");
                    return 2;
                }
            }
        }
    }

    let transcript_path = match &opened {
        Some(session) => session.transcript_path(),
        None => std::env::temp_dir().join(format!(
            "freehand-rs-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        )),
    };

    let shell_cfg = ShellConfig {
        cwd: workdir.clone(),
        timeout: Duration::from_secs(120),
        mode: fh_core::parse_shell_mode(cli.no_shell, cli.dry_run),
        ..ShellConfig::default()
    };

    let client = ChatClient::with_api(api, api_base, model, api_key)
        .with_options(cli.effort.clone(), false)
        .with_reasoning_effort_support(resolved.reasoning_effort);
    let executor = ShellExecutor::new(shell_cfg);
    let config = fh_store::Config::load();
    let mcp_names: Vec<String> = workspace
        .mcp
        .iter()
        .map(|server| server.name.clone())
        .collect();
    let context = fh_core::context_block(
        &workdir,
        &fh_store::home(),
        config.trust == fh_store::Trust::Always,
        &mcp_names,
    );
    let images = match cli.image.iter().map(|path| load_image(path)).collect() {
        Ok(images) => images,
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };
    if let Err(err) = fh_core::compaction_validate(config.compaction.as_ref()) {
        eprintln!("Настройка compaction в config.json неверна: {err}");
        return 2;
    }
    let context_window = cli.context_window.or(resolved.context_window);
    let compaction_config = serde_json::json!({
        "provider": provider_name,
        "model": client.model(),
        "context_window": context_window,
        "compaction": config.compaction,
    });
    let compaction = fh_core::compaction_settings(&compaction_config);
    let out_dir = session_dir.as_ref().map(|dir| dir.join("outputs"));
    // Хуки человека из домашнего config.json: pre_bash может отменить команду.
    let hook_session = opened
        .as_ref()
        .map(|session| session.info().id.clone())
        .unwrap_or_default();
    let hooks = fh_core::HookSet::new(&fh_store::home(), &workdir);
    if !hook_session.is_empty() {
        hooks.on_session_start(&hook_session);
    }
    let pre_hooks = hooks.clone();
    let pre_session = hook_session.clone();
    let post_hooks = hooks.clone();
    let post_session = hook_session.clone();
    let turn_hooks = hooks.clone();
    let turn_session = hook_session.clone();
    let cfg = AgentConfig {
        max_turns: cli.max_turns,
        transcript_path,
        initial_messages: initial,
        workdir,
        session_dir,
        context,
        images,
        compaction,
        context_window,
        provider: provider_name,
        out_dir,
        pricing: resolved.pricing,
        max_cost_usd: cli.max_cost,
        progress_updates: config.progress_updates == Some(true),
        pre_bash: Some(Arc::new(move |command: &str| {
            pre_hooks.pre_bash(&pre_session, command)
        })),
        post_bash: Some(Arc::new(
            move |command: &str, exit_code: i32, duration_s: f64| {
                post_hooks.post_bash(&post_session, command, exit_code, duration_s);
            },
        )),
        post_turn: Some(Arc::new(move |turn: u32| {
            turn_hooks.post_turn(&turn_session, turn);
        })),
        ..AgentConfig::default()
    };

    let cancel = CancellationToken::new();
    let cancel_for_signal = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel_for_signal.cancel();
        }
    });

    let json = cli.json;
    let streamed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let streamed_for_event = streamed.clone();
    let turns = Arc::new(AtomicU32::new(0));
    let turns_for_event = turns.clone();
    let lang_for_event = lang;
    let mut printer = move |event: &SeqEvent| {
        if json {
            if let Ok(line) = serde_json::to_string(event) {
                println!("{line}");
            }
            return;
        }
        match &event.event {
            fh_core::Event::Text { delta, .. } => {
                streamed_for_event.store(true, Ordering::Relaxed);
                print!("{delta}");
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
            fh_core::Event::ToolStarted { command, .. } => {
                eprintln!("  ├─ shell {command}");
            }
            fh_core::Event::ToolFinished {
                outcome,
                exit_code,
                duration_ms,
                stderr_preview,
                ..
            } => {
                let code = exit_code
                    .map(|c| format!(" (exit {c})"))
                    .unwrap_or_default();
                eprintln!("  ├─ {outcome}{code} · {} мс", duration_ms);
                if !stderr_preview.is_empty() {
                    eprintln!("  │   {}", stderr_preview.trim());
                }
            }
            fh_core::Event::Result { turns: done, .. } => {
                turns_for_event.store(*done, Ordering::Relaxed);
            }
            fh_core::Event::Error { message } => {
                let _ = lang_for_event;
                eprintln!("Ошибка: {message}");
            }
            fh_core::Event::CompactionStarted { .. } => {
                eprintln!("{}", fh_i18n::tr(lang_for_event, "compact.start"));
            }
            fh_core::Event::Compaction {
                tokens_before,
                estimated_tokens_after,
                ..
            } => {
                eprintln!(
                    "{}",
                    fh_i18n::tr(lang_for_event, "compact.done")
                        .replace("{from}", &fh_tui::group_digits(*tokens_before))
                        .replace("{to}", &fh_tui::group_digits(*estimated_tokens_after))
                );
            }
            fh_core::Event::CompactionFailed { error } => {
                eprintln!(
                    "{}",
                    fh_i18n::tr(lang_for_event, "compact.failed").replace("{error}", error)
                );
            }
            _ => {}
        }
    };

    let code = match fh_core::run_task(&client, &executor, &cfg, task, cancel, &mut printer).await {
        Ok(text) => {
            if !json {
                println!();
                if !streamed.load(Ordering::Relaxed) {
                    println!("{text}");
                }
            }
            0
        }
        Err(fh_core::AgentError::Stopped { status, summary }) => {
            let code = status.exit_code();
            if !json {
                if code == 0 {
                    println!("{summary}");
                } else {
                    eprintln!("{summary}");
                }
            }
            code
        }
        Err(fh_core::AgentError::Provider(err)) => {
            if !json {
                eprintln!("Ошибка провайдера: {err}");
            }
            // Резервная модель из default-model.json: одна повторная попытка на другой модели.
            let fallback = workspace
                .fallbacks()
                .into_iter()
                .map(|resolved| resolved.model)
                .find(|model| Some(model.as_str()) != cli.model.as_deref());
            if let Some(model) = fallback {
                if !json {
                    eprintln!("Провайдер недоступен, переключаюсь на {model}");
                }
                let mut retry = cli.clone();
                retry.model = Some(model);
                return Box::pin(run_task_async(&retry, lang, task)).await;
            }
            4
        }
        Err(err) => {
            eprintln!("Ошибка: {err}");
            5
        }
    };

    if let Some(session) = &opened {
        let done = turns.load(Ordering::Relaxed);
        if done > 0 {
            let _ = session.record_turn(done);
        }
    }
    drop(opened);
    code
}

fn sessions_cmd(lang: Lang, action: &SessionsCmd) -> i32 {
    let store = Store::new();
    match action {
        SessionsCmd::List { json } => {
            let rows = match store.list() {
                Ok(rows) => rows,
                Err(err) => {
                    eprintln!("{err}");
                    return 2;
                }
            };
            if *json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).unwrap_or_default()
                );
                return 0;
            }
            if rows.is_empty() {
                println!("{}", tr(lang, "sessions.empty"));
                return 0;
            }
            println!("{}", tr(lang, "sessions.header"));
            for row in rows {
                println!(
                    "{}  {}  {:>3}  {}",
                    row.id, row.created, row.turns, row.title
                );
            }
            0
        }
        SessionsCmd::Show { id, json } => match store.read(id) {
            Ok((row, messages)) => {
                if *json {
                    let out = serde_json::json!({ "session": row, "messages": messages });
                    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
                    return 0;
                }
                println!("{} {}", tr(lang, "sessions.show.title"), row.id);
                println!("  {}: {}", tr(lang, "sessions.field.cwd"), row.cwd);
                println!("  {}: {}", tr(lang, "sessions.field.created"), row.created);
                println!("  {}: {}", tr(lang, "sessions.field.turns"), row.turns);
                if !row.title.is_empty() {
                    println!("  {}: {}", tr(lang, "sessions.field.title"), row.title);
                }
                for message in &messages {
                    let role = message
                        .get("role")
                        .and_then(|value| value.as_str())
                        .unwrap_or("?");
                    let text = message_text(message);
                    if text.is_empty() {
                        continue;
                    }
                    println!();
                    println!("{}: {}", role_label(lang, role), clip(&text, 500));
                }
                0
            }
            Err(err) => {
                eprintln!("{err}");
                2
            }
        },
        SessionsCmd::Export { id, out } => match store.read(id) {
            Ok((row, messages)) => {
                let title = if row.title.is_empty() {
                    row.id.clone()
                } else {
                    row.title.clone()
                };
                let mut text = format!("# {title}\n\n");
                for message in &messages {
                    let role = message
                        .get("role")
                        .and_then(|value| value.as_str())
                        .unwrap_or("?");
                    let body = message_text(message);
                    if body.is_empty() {
                        continue;
                    }
                    text.push_str(&format!("## {}\n\n{}\n\n", role_label(lang, role), body));
                }
                match out {
                    Some(path) => {
                        if let Err(err) = std::fs::write(path, text) {
                            eprintln!("{err}");
                            return 2;
                        }
                        0
                    }
                    None => {
                        print!("{text}");
                        0
                    }
                }
            }
            Err(err) => {
                eprintln!("{err}");
                2
            }
        },
        SessionsCmd::Remove { id, yes } => {
            if !*yes {
                eprintln!("{}", tr(lang, "sessions.remove.confirm"));
                return 2;
            }
            match store.open(id) {
                Ok(session) => {
                    let dir = session.dir().to_path_buf();
                    drop(session);
                    match std::fs::remove_dir_all(&dir) {
                        Ok(()) => 0,
                        Err(err) => {
                            eprintln!("{err}");
                            2
                        }
                    }
                }
                Err(err) => {
                    eprintln!("{err}");
                    2
                }
            }
        }
        SessionsCmd::Import { id, from, json } => match store.import_python(id, from.as_deref()) {
            Ok(report) => {
                if *json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    );
                    return 0;
                }
                println!(
                    "{} {} → {}",
                    tr(lang, "sessions.imported"),
                    report.id,
                    report.path.display()
                );
                println!("  {}: {}", tr(lang, "sessions.messages"), report.messages);
                for warning in &report.warnings {
                    println!("  {} {warning}", tr(lang, "sessions.warning"));
                }
                0
            }
            Err(err) => {
                eprintln!("{err}");
                2
            }
        },
    }
}

fn undo_cmd(lang: Lang, session: Option<&str>, force: bool, list: bool, json: bool) -> i32 {
    let store = Store::new();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let opened = match session {
        Some(prefix) => store.open(prefix),
        None => match store.latest_for(&cwd) {
            Ok(Some(row)) => store.open(&row.id),
            Ok(None) => {
                eprintln!("{}", tr(lang, "undo.no_session"));
                return 2;
            }
            Err(err) => {
                eprintln!("{err}");
                return 2;
            }
        },
    };
    let session = match opened {
        Ok(session) => session,
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };
    let snapshots = session.snapshots();

    if list {
        return match snapshots.entries() {
            Ok(entries) if entries.is_empty() => {
                println!("{}", tr(lang, "undo.none"));
                0
            }
            Ok(entries) => {
                println!("{}", tr(lang, "undo.list.title"));
                for entry in entries {
                    let open = if entry.after.is_some() {
                        ""
                    } else {
                        tr(lang, "undo.open")
                    };
                    println!(
                        "{}  {}  {}{open}",
                        entry.checkpoint,
                        fh_store::format_unix(entry.time),
                        entry.label
                    );
                }
                0
            }
            Err(err) => {
                eprintln!("{err}");
                2
            }
        };
    }

    match snapshots.undo_last(force) {
        Ok(report) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
                return 0;
            }
            if report.changes.is_empty() {
                println!("{}", tr(lang, "undo.no_changes"));
            } else {
                println!("{} {}", tr(lang, "undo.done"), report.checkpoint.label);
                for row in &report.changes {
                    println!("  {}  {}", row.status, row.path);
                }
            }
            0
        }
        Err(SnapshotError::Conflict { paths }) => {
            eprintln!("{}", tr(lang, "undo.conflict"));
            for path in paths {
                eprintln!("  {path}");
            }
            3
        }
        Err(SnapshotError::Empty) => {
            println!("{}", tr(lang, "undo.none"));
            0
        }
        Err(err) => {
            eprintln!("{err}");
            2
        }
    }
}

fn message_text(message: &serde_json::Value) -> String {
    if let Some(content) = message.get("content") {
        match content {
            serde_json::Value::String(text) => return text.clone(),
            serde_json::Value::Array(parts) => {
                return parts
                    .iter()
                    .filter_map(|part| part.get("text").and_then(|value| value.as_str()))
                    .collect::<Vec<_>>()
                    .join("");
            }
            _ => {}
        }
    }
    if let Some(calls) = message.get("tool_calls").and_then(|value| value.as_array()) {
        let names: Vec<_> = calls
            .iter()
            .filter_map(|call| {
                call.get("function")
                    .and_then(|function| function.get("name"))
                    .and_then(|value| value.as_str())
            })
            .collect();
        if !names.is_empty() {
            return format!("({})", names.join(", "));
        }
    }
    String::new()
}

fn role_label(lang: Lang, role: &str) -> &'static str {
    match role {
        "user" => tr(lang, "role.user"),
        "assistant" => tr(lang, "role.assistant"),
        "system" => tr(lang, "role.system"),
        "tool" => tr(lang, "role.tool"),
        _ => tr(lang, "role.other"),
    }
}

fn clip(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

fn login_command(provider: &str, api_key: &str) -> i32 {
    if api_key.trim().is_empty() {
        eprintln!("Пустой API-ключ");
        return 2;
    }
    match fh_store::AuthStore::new().set(provider, api_key.trim()) {
        Ok(()) => {
            println!("Ключ сохранён: {provider}");
            0
        }
        Err(err) => {
            eprintln!("Не удалось сохранить ключ: {err}");
            2
        }
    }
}

fn logout_command(provider: &str) -> i32 {
    match fh_store::AuthStore::new().remove(provider) {
        Ok(()) => {
            println!("Ключ удалён: {provider}");
            0
        }
        Err(err) => {
            eprintln!("Не удалось удалить ключ: {err}");
            2
        }
    }
}

fn check_command(lang: Lang, cli: &Cli) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("runtime: {err}");
            return 5;
        }
    };
    runtime.block_on(check_async(lang, cli))
}

async fn check_async(lang: Lang, cli: &Cli) -> i32 {
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let workspace = Workspace::discover(&cwd);
    let Some(resolved) = workspace.resolve(
        cli.model.as_deref(),
        cli.api_base.as_deref(),
        cli.api_key_env.as_deref(),
    ) else {
        eprintln!("{}", tr(lang, "check.no_model"));
        return 2;
    };
    let client = ChatClient::with_api(
        &resolved.api,
        resolved.base_url.clone(),
        resolved.model.clone(),
        resolved.api_key.clone(),
    )
    .with_reasoning_effort_support(resolved.reasoning_effort);
    let messages = vec![json!({"role": "user", "content": "Reply with OK only."})];
    let mut rx = match client.stream(&messages, &[]).await {
        Ok(rx) => rx,
        Err(err) => {
            eprintln!("{}: {err}", tr(lang, "check.failed"));
            return 2;
        }
    };
    let mut text = String::new();
    while let Some(item) = rx.recv().await {
        match item {
            Ok(fh_providers::Delta::Text(part)) => text.push_str(&part),
            Ok(fh_providers::Delta::Finish(_)) => break,
            Ok(_) => {}
            Err(err) => {
                eprintln!("{}: {err}", tr(lang, "check.failed"));
                return 2;
            }
        }
    }
    if text.trim().is_empty() {
        eprintln!("{}", tr(lang, "check.empty"));
        return 2;
    }
    println!(
        "{}: {} / {} — {}",
        tr(lang, "check.ok"),
        resolved.provider,
        resolved.model,
        text.trim()
    );
    0
}

fn trace_command(lang: Lang, id: Option<&str>, json: bool) -> i32 {
    let store = Store::new();
    let id = match id {
        Some(id) => id.to_string(),
        None => match store.list() {
            Ok(rows) => match rows.first() {
                Some(row) => row.id.clone(),
                None => {
                    println!("{}", tr(lang, "sessions.empty"));
                    return 0;
                }
            },
            Err(err) => {
                eprintln!("{err}");
                return 2;
            }
        },
    };
    match store.read(&id) {
        Ok((row, messages)) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "session": row,
                        "messages": messages,
                    }))
                    .unwrap_or_default()
                );
                return 0;
            }
            println!("{} {}", tr(lang, "sessions.show.title"), row.id);
            for (index, message) in messages.iter().enumerate() {
                let role = message
                    .get("role")
                    .and_then(|value| value.as_str())
                    .unwrap_or("?");
                let text = message_text(message);
                println!();
                println!("[{}] {}:", index + 1, role_label(lang, role));
                if !text.is_empty() {
                    println!("{text}");
                }
                if let Some(calls) = message.get("tool_calls").and_then(|value| value.as_array()) {
                    for call in calls {
                        let name = call
                            .get("function")
                            .and_then(|function| function.get("name"))
                            .and_then(|value| value.as_str())
                            .unwrap_or("?");
                        let args = call
                            .get("function")
                            .and_then(|function| function.get("arguments"))
                            .and_then(|value| value.as_str())
                            .unwrap_or("");
                        println!("  tool_call: {name} {args}");
                    }
                }
            }
            0
        }
        Err(err) => {
            eprintln!("{err}");
            2
        }
    }
}

fn update_command(check: bool) -> i32 {
    let mut root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if root.join(".git").exists() && root.join("Cargo.toml").exists() {
            break;
        }
        if !root.pop() {
            eprintln!("Не найден git-репозиторий проекта");
            return 2;
        }
    }
    if check {
        let status = Command::new("git")
            .args(["-C", &root.to_string_lossy(), "fetch", "--quiet"])
            .status();
        if !matches!(status, Ok(status) if status.success()) {
            eprintln!("git fetch не удался");
            return 2;
        }
        let output = Command::new("git")
            .args([
                "-C",
                &root.to_string_lossy(),
                "rev-list",
                "--count",
                "HEAD..@{u}",
            ])
            .output();
        match output {
            Ok(output) if output.status.success() => {
                let behind = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if behind == "0" {
                    println!("Обновлений нет");
                } else {
                    println!("Доступно коммитов: {behind}");
                }
                0
            }
            _ => {
                eprintln!("Не удалось сравнить с upstream");
                2
            }
        }
    } else {
        let status = Command::new("git")
            .args(["-C", &root.to_string_lossy(), "pull", "--ff-only"])
            .status();
        if !matches!(status, Ok(status) if status.success()) {
            eprintln!("git pull --ff-only не удался");
            return 2;
        }
        let status = Command::new("cargo")
            .args(["build", "--workspace", "--release"])
            .current_dir(&root)
            .status();
        if matches!(status, Ok(status) if status.success()) {
            println!("Собрано: {}", root.join("target/release/fh.exe").display());
            0
        } else {
            eprintln!("cargo build --release не удался");
            2
        }
    }
}

fn gc_command(dry_run: bool) -> i32 {
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(7 * 24 * 60 * 60))
        .unwrap_or(std::time::UNIX_EPOCH);
    let mut roots = vec![(fh_store::home().join("trash"), true)];
    roots.push((std::env::temp_dir(), false));
    let mut removed = 0usize;
    let mut bytes = 0u64;
    for (root, all) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !all && !name.starts_with("fh-") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if modified > cutoff {
                continue;
            }
            let size = if meta.is_file() { meta.len() } else { 0 };
            println!(
                "{}{}",
                if dry_run { "would remove " } else { "remove " },
                path.display()
            );
            if !dry_run {
                let result = if meta.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
                if result.is_err() {
                    eprintln!("не удалось удалить {}", path.display());
                    continue;
                }
            }
            removed += 1;
            bytes = bytes.saturating_add(size);
        }
    }
    if dry_run {
        println!("будет удалено: {removed} объектов, ~{bytes} байт");
    } else {
        println!("удалено: {removed} объектов, ~{bytes} байт");
    }
    0
}

fn status_command(lang: Lang, cli: &Cli) {
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let workspace = Workspace::discover(&cwd);
    let resolved = workspace.resolve(
        cli.model.as_deref(),
        cli.api_base.as_deref(),
        cli.api_key_env.as_deref(),
    );
    let config = fh_store::Config::load();
    let trust = if config.trust == fh_store::Trust::Always {
        "always"
    } else {
        "ask"
    };
    println!("{} {}", prog(), env!("CARGO_PKG_VERSION"));
    println!("cwd: {}", cwd.display());
    println!("trust: {trust}");
    println!("mcp: {} servers", workspace.mcp.len());
    let auth = fh_store::AuthStore::new().providers();
    println!(
        "auth: {}",
        if auth.is_empty() {
            "—".to_string()
        } else {
            auth.join(", ")
        }
    );
    if let Some(resolved) = resolved {
        println!("provider: {}", resolved.provider);
        println!("model: {}", resolved.model);
        println!("api: {}", resolved.api);
        println!("base: {}", resolved.base_url);
        println!(
            "key: {}",
            if resolved.api_key.is_some() {
                "configured"
            } else {
                "missing"
            }
        );
        println!("context: {:?}", resolved.context_window);
    } else {
        println!("model: not configured");
    }
    let fallbacks: Vec<String> = workspace
        .fallbacks()
        .into_iter()
        .map(|resolved| resolved.model)
        .collect();
    if !fallbacks.is_empty() {
        println!("fallback: {}", fallbacks.join(", "));
    }
    let _ = lang;
}

fn skills_command(lang: Lang, cli: &Cli) {
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config = fh_store::Config::load();
    let list = fh_core::skill_list(
        &cwd,
        &fh_store::home(),
        config.trust == fh_store::Trust::Always,
    );
    if list.is_empty() {
        println!("{}", tr(lang, "cli.skills.none"));
        return;
    }
    for (name, description, path) in list {
        println!("{name}\t{description}\t{}", path.display());
    }
}

fn stats_command(json: bool) {
    let store = Store::new();
    let rows = match store.list() {
        Ok(rows) => rows,
        Err(err) => {
            eprintln!("Не удалось прочитать сессии: {err}");
            return;
        }
    };
    let mut input = 0u64;
    let mut output = 0u64;
    let mut entries = Vec::new();
    for row in &rows {
        let path = row.path.join(".state").join("meta.json");
        let meta: Value = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| json!({}));
        let i = meta
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let o = meta
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        input = input.saturating_add(i);
        output = output.saturating_add(o);
        entries.push(json!({
            "id": row.id,
            "title": row.title,
            "input_tokens": i,
            "output_tokens": o,
        }));
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "sessions": entries,
                "input_tokens": input,
                "output_tokens": output,
            }))
            .unwrap_or_default()
        );
        return;
    }
    println!("sessions: {}", rows.len());
    println!("input: {input}");
    println!("output: {output}");
    println!("total: {}", input.saturating_add(output));
}

// ---- persistent stdio daemon -------------------------------------------------

/// Сколько демон живёт без запросов.
const MCP_DAEMON_IDLE: std::time::Duration = std::time::Duration::from_secs(300);

/// Файл состояния демона: порт и токен.
fn daemon_state_path(name: &str) -> std::path::PathBuf {
    let safe: String = name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    fh_store::home()
        .join(".state")
        .join(format!("mcp-{safe}.json"))
}

fn read_daemon_state(path: &std::path::Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let port = u16::try_from(value.get("port")?.as_u64()?).ok()?;
    let token = value.get("token")?.as_str()?.to_string();
    Some((port, token))
}

/// Запустить демон отдельным процессом без окна.
fn start_daemon(name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let mut command = std::process::Command::new(exe);
    command
        .args(["mcp", "_daemon", name])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map_err(|err| format!("MCP daemon: {err}"))?;
    Ok(())
}

/// Запрос через демон: поднять, если нужно, и обменяться строкой JSON.
fn daemon_request(server: &McpServer, method: &str, params: Value) -> Result<Value, String> {
    let path = daemon_state_path(&server.name);
    let mut state = read_daemon_state(&path);
    if state.is_none() {
        start_daemon(&server.name)?;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            state = read_daemon_state(&path);
            if state.is_some() {
                break;
            }
        }
    }
    let (port, token) = state.ok_or_else(|| "MCP daemon: не удалось запустить".to_string())?;
    use std::io::{BufRead, BufReader, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
        .map_err(|err| format!("MCP daemon: {err}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(120)));
    let request = json!({ "token": token, "method": method, "params": params });
    writeln!(stream, "{request}").map_err(|err| err.to_string())?;
    stream.flush().map_err(|err| err.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|err| err.to_string())?;
    serde_json::from_str(&line).map_err(|err| format!("MCP daemon: {err}"))
}

/// Демон: держит stdio-сервер живым и отвечает по loopback.
fn daemon_serve(name: &str) -> i32 {
    let server = match find_mcp(name) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let Some(program) = server.command.clone() else {
        eprintln!("MCP daemon: нужен stdio-сервер (command)");
        return 2;
    };
    let mut child = match std::process::Command::new(&program)
        .args(&server.args)
        .envs(
            server
                .env
                .iter()
                .map(|(key, value)| (key.clone(), expand_env(value))),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            eprintln!("MCP daemon: {program}: {err}");
            return 1;
        }
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        eprintln!("MCP daemon: нет потоков сервера");
        return 1;
    };
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(stdout).lines();
    let mut next_id = 0u64;
    let send = |stdin: &mut std::process::ChildStdin, id: u64, method: &str, params: &Value| {
        use std::io::Write;
        let value = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(stdin, "{value}")?;
        stdin.flush()
    };
    let read_id = |reader: &mut std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
                   id: u64|
     -> Option<Value> {
        loop {
            let line = reader.next()?.ok()?;
            let value: Value = serde_json::from_str(&line).ok()?;
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return Some(value);
            }
        }
    };
    let hello = json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": { "name": "fh", "version": fh_core::VERSION }
    });
    if send(&mut stdin, next_id, "initialize", &hello).is_err()
        || read_id(&mut reader, next_id).is_none()
    {
        eprintln!("MCP daemon: сервер не ответил на initialize");
        return 1;
    }
    {
        use std::io::Write;
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let _ = writeln!(stdin, "{note}");
        let _ = stdin.flush();
    }
    next_id += 1;

    let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("MCP daemon: {err}");
            return 1;
        }
    };
    let port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(_) => return 1,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let token = format!(
        "{:016x}",
        now ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    );
    let state_path = daemon_state_path(name);
    if let Some(parent) = state_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let state = json!({ "port": port, "token": token, "pid": std::process::id() });
    if let Err(err) = fh_store::atomic_write(&state_path, state.to_string().as_bytes()) {
        eprintln!("MCP daemon: {err}");
        return 1;
    }
    let _ = listener.set_nonblocking(true);

    let mut last = std::time::Instant::now();
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                use std::io::{BufRead, BufReader, Write};
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut request = String::new();
                let ok = BufReader::new(&stream).read_line(&mut request).is_ok();
                if !ok {
                    continue;
                }
                let parsed: Value = match serde_json::from_str(&request) {
                    Ok(value) => value,
                    Err(_) => continue,
                };
                if parsed.get("token").and_then(Value::as_str) != Some(token.as_str()) {
                    let _ = writeln!(&stream, "{}", json!({ "error": "unauthorized" }));
                    continue;
                }
                last = std::time::Instant::now();
                let method = parsed
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));
                next_id += 1;
                let response = match send(&mut stdin, next_id, &method, &params) {
                    Err(err) => json!({ "error": err.to_string() }),
                    Ok(()) => read_id(&mut reader, next_id)
                        .unwrap_or_else(|| json!({ "error": "сервер закрыл поток" })),
                };
                let _ = writeln!(&mut stream, "{response}");
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if last.elapsed() >= MCP_DAEMON_IDLE {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&state_path);
    0
}

#[cfg(test)]
mod mcp_tests {
    use super::*;

    #[test]
    fn add_list_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fh-mcp-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("mcp.json");
        assert_eq!(
            mcp_add_at(&path, "ctx", Some("http://127.0.0.1:1/mcp"), &[], false),
            0
        );
        assert!(mcp_servers(&path).contains_key("ctx"), "сервер записан");
        assert_eq!(mcp_remove_at(&path, "ctx"), 0);
        assert!(mcp_servers(&path).is_empty(), "сервер удалён");
        assert_eq!(mcp_remove_at(&path, "ctx"), 1, "повторное удаление — код 1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn result_text_covers_resources_and_structured_content() {
        let result = json!({
            "content": [
                { "type": "text", "text": "привет" },
                { "type": "resource_link", "uri": "file:///a" }
            ]
        });
        assert_eq!(mcp_result_text(&result), "привет\n[resource file:///a]");
        let structured = json!({ "structuredContent": { "a": 1 } });
        assert!(
            mcp_result_text(&structured).contains("\"a\": 1"),
            "пустой текст → structuredContent"
        );
    }

    #[test]
    fn parses_sse_payload() {
        let body = "event: message\ndata: {\"result\":{\"tools\":[]}}\n\n";
        let value = parse_mcp_body(body, Some(1)).expect("json");
        assert_eq!(value["result"]["tools"], json!([]));
    }

    #[test]
    fn parses_a_multiline_data_event() {
        let body = "event: message\ndata: {\"id\":2,\ndata: \"result\":{\"ok\":true}}\n\n";
        let value = parse_mcp_body(body, Some(2)).expect("json");
        assert_eq!(value["result"]["ok"], json!(true));
    }

    #[test]
    fn picks_the_answer_by_id_and_skips_notifications() {
        let body = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
data: {\"id\":7,\"result\":{\"tools\":[1]}}\n\n";
        let value = parse_mcp_body(body, Some(7)).expect("json");
        assert_eq!(value["result"]["tools"], json!([1]));
    }

    #[test]
    fn takes_the_last_answer_when_the_id_is_unknown() {
        let body =
            "data: {\"id\":1,\"result\":{\"a\":1}}\n\ndata: {\"id\":2,\"result\":{\"a\":2}}\n\n";
        let value = parse_mcp_body(body, Some(99)).expect("json");
        assert_eq!(value["result"]["a"], json!(2));
    }
}
