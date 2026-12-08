//! `fh` — командная строка freehand-rs.
//!
//! W0: `doctor`, `plan`. W1: `-p` и `--json` — один сквозной сценарий
//! «задача → вызов инструмента → результат → ответ».

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use clap::{Parser, Subcommand};
use fh_core::{AgentConfig, SeqEvent, ShellExecutor};
use fh_i18n::{tr, Lang};
use fh_providers::ChatClient;
use fh_shell::ShellConfig;
use tokio_util::sync::CancellationToken;

#[derive(Parser, Debug)]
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

    /// Имя переменной окружения с ключом
    #[arg(long = "api-key-env", default_value = "OPENAI_API_KEY")]
    api_key_env: String,

    /// Максимум ходов
    #[arg(long = "max-turns", default_value_t = 100)]
    max_turns: u32,

    /// Запретить исполнение команд
    #[arg(long = "no-shell")]
    no_shell: bool,

    /// Не исполнять команды, только показать, что было бы выполнено
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Рабочий каталог (по умолчанию текущий)
    #[arg(long = "cwd")]
    cwd: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Проверить окружение: оболочки, каталог данных, кодировку
    Doctor,
    /// Показать волны порта и их статус
    Plan,
}

fn main() {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(_) => {
            eprintln!("Ошибка в аргументах командной строки.");
            eprintln!("Справка: fh --help");
            std::process::exit(2);
        }
    };

    let lang = cli
        .lang
        .as_deref()
        .and_then(Lang::from_tag)
        .unwrap_or_else(Lang::from_env);

    if cli.version {
        println!("fh {}", fh_core::VERSION);
        return;
    }
    if cli.help || (cli.command.is_none() && cli.task.is_none()) {
        print_help(lang);
        return;
    }

    match (&cli.command, &cli.task) {
        (Some(Cmd::Doctor), _) => doctor(lang),
        (Some(Cmd::Plan), _) => plan(lang),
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
            println!("fh {} — {}", fh_core::VERSION, tr(lang, "app.about"));
            println!();
            println!("Использование:");
            println!("  fh [--lang ru|en] <команда>");
            println!("  fh -p \"задача\" [--json] [--model M] [--api-base URL]");
            println!();
            println!("Команды:");
            println!("  doctor   Проверить окружение: оболочки, каталог данных, кодировку");
            println!("  plan     Показать волны порта и их статус");
            println!();
            println!("Опции запуска задачи:");
            println!("  -p, --print <ЗАДАЧА>    выполнить задачу без интерфейса");
            println!("      --json              одно событие JSON на строку");
            println!("      --provider <имя>    по умолчанию openai-chat");
            println!("      --api-base <URL>    корень API, включая /v1");
            println!("      --model <имя>       модель провайдера");
            println!("      --api-key-env <имя> переменная с ключом (по умолчанию OPENAI_API_KEY)");
            println!("      --max-turns <N>     предел ходов (по умолчанию 100)");
            println!("      --no-shell          запретить исполнение команд");
            println!("      --dry-run           не исполнять, показать команды");
            println!("      --cwd <путь>        рабочий каталог");
            println!();
            println!("Общие опции:");
            println!("  --lang <ru|en>   Язык интерфейса (по умолчанию ru)");
            println!("  -h, --help       Показать эту справку");
            println!("  -V, --version    Показать версию");
        }
        Lang::En => {
            println!("fh {} — {}", fh_core::VERSION, tr(lang, "app.about"));
            println!();
            println!("Usage:");
            println!("  fh [--lang ru|en] <command>");
            println!("  fh -p \"task\" [--json] [--model M] [--api-base URL]");
            println!();
            println!("Commands:");
            println!("  doctor   Check the environment: shells, data directory, encoding");
            println!("  plan     Show the port waves and their status");
            println!();
            println!("Task options:");
            println!("  -p, --print <TASK>     run a task headless");
            println!("      --json             one JSON event per line");
            println!("      --provider <name>  openai-chat by default");
            println!("      --api-base <URL>   API root including /v1");
            println!("      --model <name>     provider model");
            println!("      --api-key-env <n>  env var with the key (default OPENAI_API_KEY)");
            println!("      --max-turns <N>    turn limit (default 100)");
            println!("      --no-shell         forbid command execution");
            println!("      --dry-run          do not execute, show commands");
            println!("      --cwd <path>       working directory");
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
    match Command::new("chcp").output() {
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
    println!("fh {} — {}", fh_core::VERSION, tr(lang, "doctor.title"));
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
        println!("Каталог данных появится при первом запуске агента (W2).");
    }
}

fn plan(lang: Lang) {
    println!("{}", tr(lang, "plan.title"));
    println!();
    let rows = [
        ("plan.w0", true),
        ("plan.w1", true),
        ("plan.w2", false),
        ("plan.w3", false),
        ("plan.w4", false),
        ("plan.w5", false),
        ("plan.w6", false),
        ("plan.w7", false),
        ("plan.w8", false),
        ("plan.w9", false),
    ];
    for (key, started) in rows {
        let status = if started {
            tr(lang, "plan.status.wip")
        } else {
            tr(lang, "plan.status.todo")
        };
        println!("{}: {}", tr(lang, key), status);
    }
    println!();
    println!("{}", tr(lang, "plan.hint"));
}

fn run_cli(cli: &Cli, lang: Lang, task: &str) -> i32 {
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
    if cli.provider != "openai-chat" {
        eprintln!(
            "Провайдер {} в W1 не поддержан: используйте openai-chat.",
            cli.provider
        );
        return 2;
    }

    let api_base = cli
        .api_base
        .clone()
        .or_else(|| std::env::var("FREEHAND_API_BASE").ok())
        .or_else(|| std::env::var("OPENAI_CHAT_API_BASE").ok());
    let Some(api_base) = api_base else {
        eprintln!("Не задан --api-base (или FREEHAND_API_BASE).");
        return 2;
    };

    let model = cli
        .model
        .clone()
        .or_else(|| std::env::var("FREEHAND_MODEL").ok())
        .unwrap_or_else(|| "gpt-4o-mini".to_string());

    let api_key = std::env::var(&cli.api_key_env)
        .ok()
        .filter(|k| !k.trim().is_empty());

    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let shell_cfg = ShellConfig {
        cwd,
        timeout: Duration::from_secs(120),
        mode: fh_core::parse_shell_mode(cli.no_shell, cli.dry_run),
        ..ShellConfig::default()
    };

    let client = ChatClient::new(api_base, model, api_key);
    let executor = ShellExecutor::new(shell_cfg);
    let cfg = AgentConfig {
        max_turns: cli.max_turns,
        transcript_path: std::env::temp_dir().join(format!(
            "freehand-rs-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        )),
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
    let streamed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let streamed_for_event = streamed.clone();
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
                streamed_for_event.store(true, std::sync::atomic::Ordering::Relaxed);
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
            fh_core::Event::Error { message } => {
                let _ = lang_for_event;
                eprintln!("Ошибка: {message}");
            }
            _ => {}
        }
    };

    match fh_core::run_task(&client, &executor, &cfg, task, cancel, &mut printer).await {
        Ok(text) => {
            if !json {
                println!();
                if !streamed.load(std::sync::atomic::Ordering::Relaxed) {
                    println!("{text}");
                }
            }
            0
        }
        Err(fh_core::AgentError::Provider(err)) => {
            eprintln!("Ошибка провайдера: {err}");
            4
        }
        Err(err) => {
            eprintln!("Ошибка: {err}");
            5
        }
    }
}
