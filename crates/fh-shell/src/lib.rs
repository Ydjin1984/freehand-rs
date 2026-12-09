//! Исполнение команд модели.
//!
//! W1: только PowerShell 7 (`pwsh`). Процесс создаётся приостановленным,
//! включается в Job Object и только потом возобновляется: потомков нельзя
//! потерять, даже если команда стартует мгновенно.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Режим исполнения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellMode {
    /// Выполнять команды.
    Allow,
    /// Не выполнять, вернуть описание (для `--dry-run`).
    DryRun,
    /// Отклонять (для `--no-shell`).
    Deny,
}

/// Как завершился вызов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Процесс завершился сам.
    Exited {
        /// Код возврата, если получен.
        code: Option<i32>,
    },
    /// Истёк таймаут, дерево завершено.
    TimedOut,
    /// Отменено пользователем, дерево завершено.
    Cancelled,
    /// Процесс не удалось запустить.
    SpawnError(String),
    /// Команда не выполнялась по политике.
    Denied(String),
}

impl Outcome {
    /// Короткое имя исхода для событий и NDJSON.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Exited { .. } => "exited",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::SpawnError(_) => "spawn_error",
            Self::Denied(_) => "denied",
        }
    }

    /// Код возврата, если он есть.
    pub fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Exited { code } => *code,
            _ => None,
        }
    }

    /// Причина для `timed_out`/`cancelled`/`spawn_error`/`denied`.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::SpawnError(reason) | Self::Denied(reason) => Some(reason),
            Self::TimedOut => Some("timeout"),
            Self::Cancelled => Some("cancelled"),
            Self::Exited { .. } => None,
        }
    }
}

/// Настройки исполнителя.
#[derive(Debug, Clone)]
pub struct ShellConfig {
    /// Оболочка: путь или имя программы.
    pub program: String,
    /// Аргументы перед командой.
    pub args: Vec<String>,
    /// Рабочий каталог.
    pub cwd: PathBuf,
    /// Таймаут по умолчанию.
    pub timeout: Duration,
    /// Лимит сохраняемого вывода (голова + хвост).
    pub output_limit: usize,
    /// Режим.
    pub mode: ShellMode,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            program: default_program(),
            args: default_args(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            timeout: Duration::from_secs(120),
            output_limit: 1024 * 1024,
            mode: ShellMode::Allow,
        }
    }
}

/// Оболочка по умолчанию для платформы.
pub fn default_program() -> String {
    if cfg!(windows) {
        "pwsh".to_string()
    } else {
        "bash".to_string()
    }
}

/// Аргументы оболочки по умолчанию.
pub fn default_args() -> Vec<String> {
    if cfg!(windows) {
        vec![
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-Command".into(),
        ]
    } else {
        vec!["-lc".into()]
    }
}

/// Описание инструмента для модели: фактическая оболочка и её правила.
pub fn tool_description(cfg: &ShellConfig) -> String {
    let (name, syntax) = if cfg!(windows) {
        (
            "PowerShell 7 (pwsh)",
            "For a job that should keep running, start it detached and log to a file: \
Start-Process pwsh -ArgumentList '-NoProfile','-Command','CMD' -RedirectStandardOutput LOG; then read LOG later.",
        )
    } else {
        (
            "bash",
            "For a job that should keep running, start it detached and log to a file: \
nohup CMD > LOG 2>&1 &  then read LOG later.",
        )
    };
    let timeout = cfg.timeout.as_secs();
    format!(
        "Run a {name} command as the current user in the session working directory. \
Returns combined stdout+stderr and the exit code; the process tree is killed after \
timeout_s seconds (default {timeout}). {syntax}"
    )
}

/// Результат вызова.
#[derive(Debug, Clone)]
pub struct RunResult {
    /// Исход.
    pub outcome: Outcome,
    /// stdout (усечён по лимиту).
    pub stdout: String,
    /// stderr (усечён по лимиту).
    pub stderr: String,
    /// Был ли вывод усечён.
    pub truncated: bool,
    /// Сколько байт stdout пришло всего.
    pub stdout_bytes: usize,
    /// Сколько байт stderr пришло всего.
    pub stderr_bytes: usize,
    /// Длительность.
    pub duration: Duration,
    /// Таймаут, действовавший для команды.
    pub timeout: Duration,
}

/// Выполнить команду.
pub async fn run(command: &str, cfg: &ShellConfig, cancel: CancellationToken) -> RunResult {
    let started = Instant::now();

    match cfg.mode {
        ShellMode::Deny => {
            return RunResult {
                outcome: Outcome::Denied("no_shell".into()),
                stdout: String::new(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 0,
                stderr_bytes: 0,
                duration: started.elapsed(),
                timeout: cfg.timeout,
            }
        }
        ShellMode::DryRun => {
            return RunResult {
                outcome: Outcome::Denied("dry_run".into()),
                stdout: format!("[dry-run] {command}"),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: command.len(),
                stderr_bytes: 0,
                duration: started.elapsed(),
                timeout: cfg.timeout,
            }
        }
        ShellMode::Allow => {}
    }

    let mut cmd = Command::new(&cfg.program);
    // Просим pwsh писать в UTF-8: иначе кириллица приходит в кодировке консоли.
    #[cfg(windows)]
    let script = format!(
        "$OutputEncoding=[Text.Encoding]::UTF8; try{{[Console]::OutputEncoding=[Text.Encoding]::UTF8}}catch{{}}; {command}"
    );
    #[cfg(not(windows))]
    let script = command.to_string();
    cmd.args(&cfg.args)
        .arg(script)
        .current_dir(&cfg.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return RunResult {
                outcome: Outcome::SpawnError(format!("spawn_failed: {err}")),
                stdout: String::new(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 0,
                stderr_bytes: 0,
                duration: started.elapsed(),
                timeout: cfg.timeout,
            }
        }
    };

    // Job Object создаётся до возобновления процесса: назначение — тоже.
    #[cfg(windows)]
    let job = match attach_job(&child) {
        Ok(job) => job,
        Err(reason) => {
            terminate_child(&mut child).await;
            return RunResult {
                outcome: Outcome::SpawnError(format!("job_assign_failed: {reason}")),
                stdout: String::new(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 0,
                stderr_bytes: 0,
                duration: started.elapsed(),
                timeout: cfg.timeout,
            };
        }
    };

    #[cfg(windows)]
    if !resume_process(&child) {
        terminate_child(&mut child).await;
        #[cfg(windows)]
        close_job(job);
        return RunResult {
            outcome: Outcome::SpawnError("resume_failed".into()),
            stdout: String::new(),
            stderr: String::new(),
            truncated: false,
            stdout_bytes: 0,
            stderr_bytes: 0,
            duration: started.elapsed(),
            timeout: cfg.timeout,
        };
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let limit = cfg.output_limit;

    let mut out_task = tokio::spawn(async move {
        match stdout {
            Some(pipe) => read_capped(pipe, limit).await,
            None => (String::new(), 0, false),
        }
    });
    let mut err_task = tokio::spawn(async move {
        match stderr {
            Some(pipe) => read_capped(pipe, limit).await,
            None => (String::new(), 0, false),
        }
    });
    let child_pid = child.id();

    let outcome = tokio::select! {
        status = child.wait() => match status {
            Ok(status) => Outcome::Exited { code: status.code() },
            Err(err) => Outcome::SpawnError(format!("wait_failed: {err}")),
        },
        _ = tokio::time::sleep(cfg.timeout) => {
            #[cfg(windows)]
            kill_job(&job);
            let _ = child.start_kill();
            let _ = child.wait().await;
            #[cfg(windows)]
            if let Some(pid) = child_pid {
                kill_tree(pid);
            }
            Outcome::TimedOut
        }
        _ = cancel.cancelled() => {
            #[cfg(windows)]
            kill_job(&job);
            let _ = child.start_kill();
            let _ = child.wait().await;
            #[cfg(windows)]
            if let Some(pid) = child_pid {
                kill_tree(pid);
            }
            Outcome::Cancelled
        }
    };

    #[cfg(windows)]
    close_job(job);

    // GUI-процесс (например, WinRAR) может унаследовать трубы и не дать EOF.
    // Не ждём читателей бесконечно: после завершения команды даём 500 мс.
    let drain = std::time::Duration::from_millis(500);
    let (stdout, stdout_bytes, out_cut) = match tokio::time::timeout(drain, &mut out_task).await {
        Ok(Ok(value)) => value,
        _ => {
            out_task.abort();
            Default::default()
        }
    };
    let (stderr, stderr_bytes, err_cut) = match tokio::time::timeout(drain, &mut err_task).await {
        Ok(Ok(value)) => value,
        _ => {
            err_task.abort();
            Default::default()
        }
    };

    RunResult {
        outcome,
        stdout,
        stderr,
        truncated: out_cut || err_cut,
        stdout_bytes,
        stderr_bytes,
        duration: started.elapsed(),
        timeout: cfg.timeout,
    }
}

async fn terminate_child(child: &mut tokio::process::Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// Читает поток целиком, сохраняя голову и хвост в пределах лимита.
/// Чтение не прекращается: иначе команда может заблокироваться на полном пайпе.
async fn read_capped<R>(mut reader: R, limit: usize) -> (String, usize, bool)
where
    R: AsyncRead + Unpin,
{
    let head_limit = limit / 2;
    let tail_limit = limit - head_limit;
    let mut head = Vec::new();
    let mut tail: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
    let mut total = 0usize;
    let mut buf = [0u8; 8192];

    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                total += n;
                let chunk = &buf[..n];
                if head.len() < head_limit {
                    let take = (head_limit - head.len()).min(chunk.len());
                    head.extend_from_slice(&chunk[..take]);
                    tail.extend(&chunk[take..]);
                } else {
                    tail.extend(chunk);
                }
                while tail.len() > tail_limit {
                    tail.pop_front();
                }
            }
        }
    }

    let mut bytes = head;
    let truncated = total > limit;
    if truncated {
        bytes.extend("\n…\n".as_bytes());
    }
    bytes.extend(tail.iter().copied());
    (decode_output(&bytes), total, truncated)
}

/// Сколько «плохих» символов в тексте (замена кодировки, управляющие, псевдографика).
fn bad_chars(text: &str) -> usize {
    text.chars()
        .filter(|ch| {
            let code = *ch as u32;
            *ch == '\u{FFFD}'
                || (code < 0x20 && !matches!(*ch, '\n' | '\r' | '\t'))
                || (0x2500..=0x259F).contains(&code)
        })
        .count()
}

/// Декодировать вывод процесса: UTF-8, иначе OEM/ANSI-кодировка консоли.
///
/// PowerShell и дочерние программы на Windows пишут в кодировке консоли
/// (обычно CP866), поэтому сырой `from_utf8_lossy` даёт «крокозябры».
fn decode_output(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    #[cfg(windows)]
    {
        let mut best: Option<(usize, String)> = None;
        // Сначала русские кодировки: интерфейс русский, а на англоязычной Windows
        // OEM-страница (437) декодирует CP866-байты без единого «плохого» символа
        // и при равном счёте перебила бы верный вариант.
        for codepage in [866, 1251, win::oem_codepage(), win::ansi_codepage()] {
            if let Some(text) = win::decode_codepage(bytes, codepage) {
                let penalty = bad_chars(&text);
                if best.as_ref().is_none_or(|(worst, _)| penalty < *worst) {
                    best = Some((penalty, text));
                }
            }
        }
        if let Some((_, text)) = best {
            return text;
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Globalization::{
        GetACP, GetOEMCP, MultiByteToWideChar, MB_ERR_INVALID_CHARS,
    };
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_ALL_ACCESS};

    /// Кодовая страница консоли (OEM).
    pub fn oem_codepage() -> u32 {
        unsafe { GetOEMCP() }
    }

    /// Системная кодовая страница (ANSI).
    pub fn ansi_codepage() -> u32 {
        unsafe { GetACP() }
    }

    /// Декодировать байты в указанной кодовой странице.
    pub fn decode_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
        if bytes.is_empty() {
            return Some(String::new());
        }
        let size = unsafe { MultiByteToWideChar(codepage, MB_ERR_INVALID_CHARS, bytes, None) };
        if size <= 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize];
        let written = unsafe {
            MultiByteToWideChar(codepage, MB_ERR_INVALID_CHARS, bytes, Some(&mut buffer))
        };
        if written <= 0 {
            return None;
        }
        buffer.truncate(written as usize);
        String::from_utf16(&buffer).ok()
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtResumeProcess(process_handle: HANDLE) -> i32;
    }

    pub struct Job(HANDLE);

    // HANDLE — это ядровый дескриптор: его можно передавать между потоками.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub fn create_job() -> Option<Job> {
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok.is_err() {
                let _ = CloseHandle(job);
                return None;
            }
            Some(Job(job))
        }
    }

    pub fn assign(job: &Job, child: &tokio::process::Child) -> Result<(), String> {
        let pid = child.id().ok_or_else(|| "no_pid".to_string())?;
        unsafe {
            let process = OpenProcess(PROCESS_ALL_ACCESS, false, pid)
                .map_err(|e| format!("open_process: {e}"))?;
            let result = AssignProcessToJobObject(job.0, process);
            let _ = CloseHandle(process);
            result.map_err(|e| format!("assign: {e}"))
        }
    }

    pub fn resume(child: &tokio::process::Child) -> bool {
        match child.raw_handle() {
            Some(handle) => unsafe { NtResumeProcess(HANDLE(handle as _)) == 0 },
            None => false,
        }
    }

    pub fn kill(job: &Job) {
        unsafe {
            let _ = TerminateJobObject(job.0, 1);
        }
    }
}

#[cfg(windows)]
use win::{assign as assign_job, create_job, kill as kill_job, resume as resume_process};

#[cfg(windows)]
fn attach_job(child: &tokio::process::Child) -> Result<win::Job, String> {
    let job = create_job().ok_or_else(|| "create_job_failed".to_string())?;
    assign_job(&job, child)?;
    Ok(job)
}

#[cfg(windows)]
fn close_job(job: win::Job) {
    drop(job);
}

#[cfg(windows)]
fn kill_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .output();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ShellConfig {
        ShellConfig {
            timeout: Duration::from_secs(20),
            ..ShellConfig::default()
        }
    }

    fn have_pwsh() -> bool {
        std::process::Command::new("pwsh")
            .arg("-NoProfile")
            .arg("-Command")
            .arg("exit 0")
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[tokio::test]
    async fn denied_by_policy() {
        let mut c = cfg();
        c.mode = ShellMode::Deny;
        let r = run("Write-Output hi", &c, CancellationToken::new()).await;
        assert_eq!(r.outcome, Outcome::Denied("no_shell".into()));
        assert!(r.stdout.is_empty());
    }

    #[test]
    fn utf8_output_passes_through() {
        assert_eq!(decode_output("Привет, мир".as_bytes()), "Привет, мир");
    }

    #[cfg(windows)]
    #[test]
    fn oem_output_is_decoded() {
        // «Привет» в CP866.
        let bytes = [0x8F, 0xE0, 0xA8, 0xA2, 0xA5, 0xE2];
        assert_eq!(decode_output(&bytes), "Привет");
    }

    #[cfg(windows)]
    #[test]
    fn ansi_output_is_decoded() {
        // «Привет» в CP1251.
        let bytes = [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];
        assert_eq!(decode_output(&bytes), "Привет");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cyrillic_output_survives_console_codepage() {
        let mut c = cfg();
        c.args = default_args();
        // Команда сама переключает вывод на CP866, как это делает pwsh в консоли.
        let r = run(
            "[Console]::OutputEncoding=[Text.Encoding]::GetEncoding(866); Write-Output 'Привет, мир'",
            &c,
            CancellationToken::new(),
        )
        .await;
        assert_eq!(r.outcome.kind(), "exited");
        assert!(
            r.stdout.contains("Привет, мир"),
            "ожидали читаемый текст, получили: {:?}",
            r.stdout
        );
    }

    #[tokio::test]
    async fn dry_run_does_not_execute() {
        let mut c = cfg();
        c.mode = ShellMode::DryRun;
        let r = run("Remove-Item nothing", &c, CancellationToken::new()).await;
        assert_eq!(r.outcome.kind(), "denied");
        assert!(r.stdout.contains("dry-run"));
    }

    #[tokio::test]
    async fn spawn_error_for_missing_program() {
        let mut c = cfg();
        c.program = "definitely-not-a-shell-xyz".into();
        let r = run("echo hi", &c, CancellationToken::new()).await;
        assert_eq!(r.outcome.kind(), "spawn_error");
        assert!(r
            .outcome
            .reason()
            .unwrap_or_default()
            .contains("spawn_failed"));
    }

    #[tokio::test]
    async fn exited_with_code_and_output() {
        if !have_pwsh() {
            return;
        }
        let r = run(
            "Write-Output 'ok'; exit 3",
            &cfg(),
            CancellationToken::new(),
        )
        .await;
        assert_eq!(r.outcome, Outcome::Exited { code: Some(3) });
        assert!(r.stdout.contains("ok"));
    }

    #[tokio::test]
    async fn timeout_kills_tree() {
        if !have_pwsh() {
            return;
        }
        let mut c = cfg();
        c.timeout = Duration::from_millis(700);
        let r = run("Start-Sleep -Seconds 10", &c, CancellationToken::new()).await;
        assert_eq!(r.outcome, Outcome::TimedOut);
        assert!(r.duration < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn cancel_kills_command() {
        if !have_pwsh() {
            return;
        }
        let token = CancellationToken::new();
        let t = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            t.cancel();
        });
        let r = run("Start-Sleep -Seconds 10", &cfg(), token).await;
        assert_eq!(r.outcome, Outcome::Cancelled);
    }

    fn process_alive(pid: u32) -> bool {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output();
        match out {
            Ok(out) => String::from_utf8_lossy(&out.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }

    #[tokio::test]
    async fn timeout_kills_grandchild() {
        if !have_pwsh() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("fh-tree-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог");
        let pid_file = dir.join("child.pid");
        let script = format!(
            "$p = Start-Process -FilePath pwsh -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -WindowStyle Hidden -PassThru; \
             $p.Id | Out-File -FilePath '{}' -Encoding ascii; Start-Sleep 30",
            pid_file.display()
        );

        let mut c = cfg();
        // Запас на запуск pwsh под параллельной нагрузкой: сам сценарий
        // записывает pid сразу, а спит 30 секунд.
        c.timeout = Duration::from_secs(6);
        c.cwd = dir.clone();
        let r = run(&script, &c, CancellationToken::new()).await;
        assert_eq!(r.outcome, Outcome::TimedOut);

        // Файл мог появиться чуть позже: ждём его, а не фиксированную паузу.
        let mut pid_text = String::new();
        for _ in 0..50 {
            pid_text = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if pid_text.trim().parse::<u32>().is_ok_and(|pid| pid > 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let pid: u32 = pid_text.trim().parse().unwrap_or(0);
        assert!(pid > 0, "pid внука не записан: {pid_text:?}");
        assert!(!process_alive(pid), "внук {pid} жив после таймаута");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn output_is_truncated_without_hanging() {
        if !have_pwsh() {
            return;
        }
        let mut c = cfg();
        c.output_limit = 1024;
        let r = run(
            "1..20000 | ForEach-Object { 'line ' + $_ }",
            &c,
            CancellationToken::new(),
        )
        .await;
        assert_eq!(r.outcome.kind(), "exited");
        assert!(r.truncated, "вывод должен быть помечен как усечённый");
        assert!(r.stdout_bytes > c.output_limit);
        assert!(r.stdout.len() < 4 * 1024);
    }
}
