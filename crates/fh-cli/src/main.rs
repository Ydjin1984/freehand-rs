//! `fh` — командная строка freehand-rs.
//!
//! Каркас W0: проверка окружения, статус волн, русская справка.
//! Агентный цикл появится в W1.
//!
//! Справка и сообщения об ошибках печатаются сами, а не clap: у clap
//! встроенные строки английские, а интерфейс здесь русский по умолчанию.

use std::process::Command;

use clap::{Parser, Subcommand};
use fh_i18n::{tr, Lang};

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

    if cli.help || cli.command.is_none() {
        print_help(lang);
        return;
    }

    match cli.command {
        Some(Cmd::Doctor) => doctor(lang),
        Some(Cmd::Plan) => plan(lang),
        None => print_help(lang),
    }
}

fn print_help(lang: Lang) {
    match lang {
        Lang::Ru => {
            println!("fh {} — {}", fh_core::VERSION, tr(lang, "app.about"));
            println!();
            println!("Использование: fh [--lang ru|en] <команда>");
            println!();
            println!("Команды:");
            println!("  doctor   Проверить окружение: оболочки, каталог данных, кодировку");
            println!("  plan     Показать волны порта и их статус");
            println!();
            println!("Опции:");
            println!("  --lang <ru|en>   Язык интерфейса (по умолчанию ru)");
            println!("  -h, --help       Показать эту справку");
            println!("  -V, --version    Показать версию");
        }
        Lang::En => {
            println!("fh {} — {}", fh_core::VERSION, tr(lang, "app.about"));
            println!();
            println!("Usage: fh [--lang ru|en] <command>");
            println!();
            println!("Commands:");
            println!("  doctor   Check the environment: shells, data directory, encoding");
            println!("  plan     Show the port waves and their status");
            println!();
            println!("Options:");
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

fn data_dir() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)?;
    Some(base.join(".freehand"))
}

fn console_utf8() -> bool {
    if !cfg!(windows) {
        return true;
    }
    let out = match Command::new("chcp").output() {
        Ok(out) => out,
        Err(_) => return false,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.contains("65001")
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
    if !pwsh && !powershell {
        println!(
            "Нужна хотя бы одна оболочка: поставьте PowerShell 7 или включите Windows PowerShell."
        );
    }
    if !utf8 {
        println!("Кириллица может отображаться неверно. Включите UTF-8: chcp 65001");
    }
    if !dir_exists {
        println!("Каталог данных появится при первом запуске агента (W1).");
    }
}

fn plan(lang: Lang) {
    println!("{}", tr(lang, "plan.title"));
    println!();

    let rows = [
        ("plan.w0", true),
        ("plan.w1", false),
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
