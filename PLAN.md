# План порта FreeHand на Rust (Windows, русская локализация)

**Репозиторий порта:** https://github.com/Ydjin1984/freehand-rs
**Рабочий каталог:** `D:\FreeHand_Rust`
**Оригинал (эталон):** [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — MIT, Microsoft Research, AgentOpt series
**Изученный коммит:** [`67dfee3`](https://github.com/microsoft/FreeHand/tree/67dfee3a8c7e3b4bb0359d8b9a77fc909db0c3e9) (2026-12-07)
**Статус:** план утверждается; код порта ещё не начат (в репозитории каркас workspace и этот план).

---

## 1. Цель и границы

Сделать **нативную Windows-сборку** агентного харнеса Freehand на Rust с **русским интерфейсом по умолчанию**, поведенчески совместимую с Python-оригиналом и не требующую Python, WSL или Git Bash.

| Компонент | Входит | Комментарий |
|---|---|---|
| Агентное ядро (цикл, контекст, инструмент shell) | да | главная ценность |
| Провайдеры (OpenAI Responses/Chat, Anthropic, Copilot, gateway) | да | включая стриминг и tool calls |
| TUI (терминальный интерфейс) | да | ratatui, паритет горячих клавиш |
| Headless (`-p`, `--json`) | да | нужен для CI и oracle-тестов |
| Сессии, снапшоты, undo, стоимость, лимиты | да | совместимость формата с Python-версией |
| MCP-клиент, ACP v1, skills, hooks, AGENTS.md | да | |
| Веб-интерфейс (`freehand web`) | да | бэкенд на axum, фронтенд переносится с локализацией |
| Workbench (файлы, git, встроенный терминал) | да | ConPTY на Windows |
| Desktop-приложение | да, позднее | Tauri v2 либо Electron-обёртка над Rust-бинаником |
| Песочница (sandbox) | **нет** | у оригинала её нет; см. раздел 9 |

Не портируем: сборку бенчмарков (`docs/benchmarks.md`), CI-скрипты Microsoft (`/.github/scripts`), их release-пайплайн.

---

## 2. Инвентаризация оригинала

Замеры по клону [microsoft/FreeHand](https://github.com/microsoft/FreeHand) (коммит `67dfee3`, 2026-12-07):

| Метрика | Значение |
|---|---|
| Python-файлов в `src/` | 46 |
| Строк Python в `src/` | ~19 400 |
| Тестовых файлов | 155 |
| Строк тестов | ~27 700 |
| Веб-фронтенд (`src/freehand/web/`) | ~1.0 МБ JS/CSS |
| Desktop (Electron) | ~60 КБ JS + предзагрузки |
| Документация | 12 файлов, ~150 КБ |

Крупнейшие модули и решение по каждому:

| Модуль | Строк | Роль | Решение в Rust |
|---|---:|---|---|
| `ui.py` | 3006 | рендер TUI, диффы, панели | `fh-tui`, ratatui |
| `runtime/agent.py` | 1725 | агентный цикл, контекст, инструменты | `fh-core` |
| `runtime/providers.py` | 1594 | 4 протокола API, SSE/WS | `fh-providers` |
| `tui.py` | 1511 | ввод, история, очереди сообщений | `fh-tui` |
| `cli.py` | 1246 | команды, флаги, headless | `fh-cli`, clap |
| `server.py` | 1165 | HTTP + SSE для веба | `fh-server`, axum |
| `control.py` | 1066 | Controller: сессия, события для UI | `fh-core::control` |
| `session.py` | 956 | каталог сессии, транскрипт, конфиг | `fh-store` |
| `workbench.py` | 722 | файлы, git, терминалы | `fh-workbench` |
| `snapshots.py` | 493 | снапшоты файлов, undo | `fh-store::snapshots` |
| `runtime/auth.py` | 431 | ключи, ChatGPT-логин | `fh-providers::auth` |
| `acp.py` | 407 | ACP v1 JSON-RPC | `fh-acp` |
| `mcp.py` | 405 | MCP-клиент | `fh-mcp` |
| `connections.py` | 347 | профили подключений | `fh-providers` |
| `export.py` | 337 | HTML-экспорт сессии | `fh-export` |
| `meter.py` | 283 | токены, стоимость, контекст | `fh-core::meter` |
| `limits.py` | 160 | лимиты контекста/вывода | `fh-core::limits` |
| `web/*` | ~1 МБ | фронтенд | остаётся JS, встраивается в бинарь |

---

## 3. Целевая архитектура

Один Cargo-workspace, один бинарь `fh`, кросс-платформенный код с `cfg(windows)`-модулями.

```mermaid
flowchart TB
  subgraph Bin["fh (bin)"]
    CLI["fh-cli: clap, команды, headless"]
  end
  subgraph UI["Интерфейсы"]
    TUI["fh-tui: ratatui + crossterm"]
    WEB["fh-server: axum + SSE"]
    ACP["fh-acp: JSON-RPC stdio"]
    DESK["fh-desktop: Tauri (позже)"]
  end
  subgraph Core["Ядро"]
    AG["fh-core: agent loop, context, tools"]
    CTL["fh-core: Controller (события для UI)"]
    MET["fh-core: meter, limits, compaction"]
  end
  subgraph IO["Внешний мир"]
    PROV["fh-providers: Responses, Chat, Anthropic, Copilot, gateway"]
    SHELL["fh-shell: pwsh/cmd/bash, Job Objects"]
    MCPC["fh-mcp: клиент MCP"]
    STORE["fh-store: sessions, snapshots, config, auth (DPAPI)"]
    WB["fh-workbench: files, git, ConPTY"]
  end
  I18N["fh-i18n: ru (по умолчанию) / en"]
  CLI --> TUI & WEB & ACP
  TUI --> CTL
  WEB --> CTL
  ACP --> CTL
  DESK --> WEB
  CTL --> AG
  AG --> PROV & SHELL & MCPC & STORE
  AG --> MET
  WB --> STORE
  TUI --> I18N
  WEB --> I18N
  CLI --> I18N
```

| Крейт | Назначение | Ключевые зависимости |
|---|---|---|
| `fh-core` | сообщения, транскрипт, цикл агента, инструменты, метр | `tokio`, `serde`, `serde_json`, `thiserror`, `tracing` |
| `fh-providers` | HTTP/SSE/WS к моделям, авторизация | `reqwest` (rustls + schannel), `tokio-tungstenite`, `eventsource-stream` |
| `fh-shell` | исполнение команд, таймауты, убийство дерева | `tokio::process`, `windows` (Job Objects) |
| `fh-store` | `%USERPROFILE%\.freehand`: сессии, снапшоты, конфиг, ключи | `serde`, `directories`, `windows` (DPAPI), `blake3` |
| `fh-tui` | терминальный интерфейс | `ratatui`, `crossterm` |
| `fh-server` | веб-API + статика | `axum`, `tower-http`, `rust-embed`, `tokio-stream` |
| `fh-mcp` | MCP-клиент (stdio и HTTP) | `rmcp` или свой JSON-RPC |
| `fh-acp` | ACP v1 | `serde_json`, `tokio` |
| `fh-workbench` | файлы, git, PTY | `git2`, `portable-pty`, `notify` |
| `fh-export` | HTML-экспорт сессии | `pulldown-cmark`, `askama` |
| `fh-i18n` | строки ru/en, плюрализация | `fluent`, `unic-langid` |
| `fh-cli` | бинарь, команды, конфиг CLI | `clap` |
| `fh-desktop` | Tauri-оболочка (фаза 9) | `tauri` 2 |

Принцип: **один бинарь**, статика веба внутри (`rust-embed`), конфиг и данные — в `%USERPROFILE%\.freehand`, как у оригинала, чтобы можно было продолжать существующие сессии.

---

## 4. Маппинг Python → Rust

| Python | Rust | Замечания |
|---|---|---|
| `threading` + `queue` (control.py) | `tokio` tasks + `mpsc`/`broadcast` | события UI — те же формы, но типизированные |
| `http.server` (stdlib) + SSE | `axum` + `tokio_stream` | сохранить loopback-only, token, Host/Origin-проверки |
| `prompt_toolkit` | `ratatui` + `crossterm` | клавиши и раскладка — по паритетному чек-листу |
| `anthropic` SDK | `reqwest` напрямую | свой тонкий клиент, без SDK |
| `json` | `serde_json` | те же имена полей в `transcript.json` |
| `pathlib` | `std::path::Path` + `camino` | нормализация Windows-путей |
| `subprocess` | `tokio::process::Command` + Job Objects | убийство дерева процессов |
| `select` (acp.py) | `tokio::select!` | |
| `dataclasses` | `struct` + `serde` | |
| `argparse` | `clap` derive | |
| `rich` (рендер Markdown) | `pulldown-cmark` + свои стили | |
| `base64`, `hmac`, `hashlib` | `base64`, `hmac`, `sha2`, `blake3` | |

---

## 5. Нативная работа на Windows

Ключевое отличие от оригинала: **на Windows нет bash**, а весь харнес построен вокруг одного bash-инструмента.

```mermaid
flowchart LR
  M["Модель"] -->|tool call| T["fh-shell"]
  T --> D{"ОС?"}
  D -->|Windows| P{"pwsh 7?"}
  P -->|да| PW["pwsh -NoProfile -NonInteractive -Command"]
  P -->|нет| PS["powershell.exe 5.1"]
  D -->|macOS/Linux| B["bash -lc"]
  PW --> J["Job Object: kill-on-close"]
  PS --> J
  B --> G["process group"]
  J --> R["stdout/stderr UTF-8, код выхода, таймаут"]
  G --> R
```

| Область | Решение |
|---|---|
| Инструмент | один `shell` (имя `bash` сохраняем как алиас для совместимости с промптом) |
| Выбор оболочки | `pwsh` → `powershell.exe` → `cmd.exe`; переопределение `shell.path` в конфиге |
| Кодировка | `chcp 65001`, `[Console]::OutputEncoding` = UTF8, декодирование с fallback CP866/CP1251 |
| Убийство процессов | Job Object с `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; при таймауте — `TerminateJobObject` |
| Длинные пути | префикс `\\?\` при > 260 символов, `canonicalize` с fallback |
| Регистр | сравнение путей без учёта регистра на Windows |
| Секреты | DPAPI (`CryptProtectData`, scope CurrentUser) вместо прав 0600; fallback — ACL на файл |
| Терминал TUI | `crossterm` + Windows Terminal; проверить кириллицу, box-drawing и `Ctrl-*` в conhost |
| Встроенный терминал workbench | ConPTY через `portable-pty` |
| HTTP | `rustls` по умолчанию, `native-tls`/schannel как опция для корпоративных прокси |
| Прокси | системные настройки Windows (WinHTTP) как источник по умолчанию |
| Установка | MSI (`cargo-wix`) + portable `.zip`; манифест winget |
| Обновление | `fh update` + проверка подписи; первое время — вручную |
| Долгие пути в git | `git2` с `core.longpaths` |

---

## 6. Русификация

Требование: **русский по умолчанию**, английский доступен как переключатель.

```mermaid
flowchart TB
  S["Строки в коде"] --> I18N["fh-i18n: ключ + ru/en"]
  I18N --> TUI["TUI: подсказки, статусы, ошибки"]
  I18N --> CLI["CLI: справка, сообщения"]
  I18N --> WEB["Web: словарь ru в i18n.js"]
  I18N --> EXP["Экспорт HTML, отчёты"]
  PROMPT["prompt.md.ru"] --> MODEL["Системный промпт модели"]
  DOCS["README.ru, docs/ru/*.md"] --> USER["Пользователь"]
```

1. **`fh-i18n`** — Fluent (нужна корректная плюрализация: «1 файл / 2 файла / 5 файлов»), `ru` — дефолт, `en` — резерв. Выбор: `--lang`, `FREEHAND_LANG`, поле `language` в `config.json`.
2. **TUI** — все подсказки, статусы, ошибки, диалоги по-русски. Слэш-команды и флаги остаются латиницей (совместимость со скриптами), добавляются русские алиасы (`/модель`, `/выход`).
3. **Веб-интерфейс** — в `web/i18n.js` уже есть механизм (словарь `zh` + `window.freehandLanguage`). Добавляем словарь `ru` (~700 строк) и переключение.
4. **Системный промпт** — `prompt.md.ru` как дефолт. Риск: часть моделей даёт чуть худшее качество на русском промпте; поэтому `--prompt-lang en` одной командой.
5. **Документация** — `README.ru.md`, `docs/ru/*.md` (usage, config, security, web-ui, workbench, acp, mcp).
6. **Что не переводится** (как в оригинале): вывод команд, код, пути, сырые ответы API и диагностика провайдеров, названия моделей и провайдеров.
7. **Форматирование** — русские формы множественного числа, даты `дд.мм.гггг`, десятичная запятая в отображении стоимости, «ё» в текстах.

---

## 7. Стратегия паритета и тестирование

Главный риск порта — «внешне работает, но ведёт себя иначе». Паритет проверяется машиной, а не глазами.

```mermaid
flowchart LR
  MOCK["mock-сервер моделей (wiremock)"] --> PY["Python freehand (эталон)"]
  MOCK --> RS["fh (Rust)"]
  PY --> G1["transcript.json, события -p --json"]
  RS --> G2["transcript.json, события -p --json"]
  G1 --> CMP["сравнение с нормализацией"]
  G2 --> CMP
  CMP --> OK["gate: паритет юнита"]
```

| Уровень | Инструмент | Что проверяет |
|---|---|---|
| Юнит | `cargo test` | чистые функции: парсинг SSE, снапшоты, лимиты, метр |
| Контракт провайдера | `wiremock` | форма запросов, ретраи, стриминг, tool calls |
| Oracle-паритет | скрипт на Python + Rust | совпадение транскрипта и последовательности событий |
| CLI | `assert_cmd` + `insta` | коды выхода, stdout/stderr, `--json` |
| TUI | `ratatui::backend::TestBackend` | кадры экрана (snapshot) в en и ru |
| Веб | Playwright | загрузка страницы, SSE, русификация |
| Нагрузка | `criterion` | регрессии по старту и обработке чанков |

Правило: **юнит считается портированным только после прохождения gate** — зелёные тесты + oracle-паритет + `clippy -D warnings`.

---

## 8. Волны работ

Порядок выбран так, чтобы как можно раньше получить **работающий на Windows CLI+TUI**, а дорогие интерфейсы (web, desktop) делать после стабильного ядра.

```mermaid
gantt
  dateFormat YYYY-MM-DD
  axisFormat %d.%m
  title Волны порта (оценка, один инженер + агент)
  section Ядро
  W0 каркас + i18n + CI          :w0, 2026-12-08, 5d
  W1 агент + 1 провайдер + shell :w1, after w0, 15d
  W2 сессии + снапшоты + метр    :w2, after w1, 12d
  section Интерфейсы
  W3 TUI                         :w3, after w2, 20d
  W4 провайдеры + auth           :w4, after w2, 14d
  W5 MCP + ACP + skills/hooks    :w5, after w4, 12d
  W6 web (axum + фронт + ru)     :w6, after w3, 18d
  W7 workbench (файлы/git/PTY)   :w7, after w6, 14d
  section Поставка
  W8 desktop (Tauri)             :w8, after w7, 14d
  W9 MSI + winget + доки + RC    :w9, after w8, 12d
```

| Волна | Содержание | Критерий готовности (gate) | Оценка |
|---|---|---|---|
| **W0** | workspace, `fh-i18n`, конфиг, логи, CI на `windows-latest`, лицензия и NOTICE | `cargo check/test/clippy` зелёные, `fh --version` печатает по-русски | 3–5 дней |
| **W1** | `fh-core` (транскрипт, цикл, инструмент `shell`), провайдер `openai-chat`, headless `-p` | агент на Windows выполняет реальную задачу через pwsh; oracle-паритет на 10 сценариях | 10–15 дней |
| **W2** | `fh-store`: сессии, `transcript.json`, снапшоты/undo, `meter`, `limits`, конфиг, DPAPI-ключи | читает сессию, созданную Python-версией; undo откатывает файлы | 8–12 дней |
| **W3** | `fh-tui`: паритет клавиш из `docs/usage.md`, стриминг, дифф, очередь, `--resume` | 100% строк таблицы клавиш работают; snapshot-тесты en/ru | 15–20 дней |
| **W4** | Responses (вкл. WS), Anthropic, Copilot, gateway, `/model`, усилия, ретраи | контрактные тесты по каждому протоколу | 10–14 дней |
| **W5** | MCP-клиент, ACP v1, skills, hooks, AGENTS.md, trust-политика | MCP-сервер подключается и вызывается; ACP проходит рукопожатие | 8–12 дней |
| **W6** | `fh-server` (axum, SSE, token/Host/Origin), статика `rust-embed`, ru-словарь | `fh web` открывается, сессии живые, интерфейс по-русски | 12–18 дней |
| **W7** | `fh-workbench`: файлы, git-статус/дифф, встроенный терминал (ConPTY) | файлы и git работают без падений | 10–14 дней |
| **W8** | desktop: Tauri v2 вокруг Rust-ядра (либо Electron над `fh web`) | установщик, окно, общие сессии с CLI | 10–14 дней |
| **W9** | MSI + zip, winget, проверка обновлений, русская документация, RC | установка на чистую Windows 10/11, запуск без Python | 8–12 дней |

Суммарно: **~90–120 человеко-дней** (4–6 месяцев для одного инженера). Ранний полезный результат: **W1+W3** (~5–6 недель) уже дают замену Python-версии в терминале.

---

## 9. Риски и меры

| Риск | Вероятность | Влияние | Мера |
|---|---|---|---|
| Расхождение поведения с оригиналом | высокая | высокое | oracle-тесты с первого дня, gate на каждый юнит |
| TUI на Windows: кириллица, `Ctrl-*`, ресайз | высокая | среднее | ранний прототип TUI на W3, тесты в conhost и Windows Terminal |
| `pwsh` отсутствует у части пользователей | средняя | среднее | fallback на `powershell.exe` 5.1 и `cmd`, предупреждение в `doctor` |
| Веб-фронтенд 1 МБ JS | высокая | среднее | не переписывать на Rust, встроить как есть + словарь `ru` |
| Desktop на Tauri ≠ Electron-паритет | средняя | низкое | допускается функциональный, а не пиксельный паритет |
| Отсутствие sandbox (как в оригинале) | — | высокое | предупреждение при первом запуске, рекомендация VM, `--dry-run` для shell |
| Лицензионная чистота форка | низкая | высокое | MIT сохранён, NOTICE с указанием upstream |
| Дрейф upstream | высокая | среднее | ежемесячный merge-обзор, oracle-тесты фиксируют поведение |

---

## 10. Репозиторий, процесс, лицензия

| Пункт | Решение |
|---|---|
| Оригинал | [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — MIT, эталон поведения |
| Репозиторий | `Ydjin1984/freehand-rs`, **приватный** (`gh repo edit --visibility public` — переключить) |
| Ветвление | `main` + `feat/<волна>-<тема>`; PR с обязательным CI |
| CI | GitHub Actions: `windows-latest` — fmt, clippy `-D warnings`, test, build; отдельный job — oracle-паритет |
| Релизы | теги `v0.x.y`, артефакты: `fh-x.y.z-x86_64-pc-windows-msvc.zip`, MSI |
| Коммиты | Conventional Commits (`feat(tui): …`) |
| Лицензия | MIT (как upstream), `NOTICE` с упоминанием Microsoft FreeHand |
| Документация | `README.md` (ru), `PLAN.md`, `docs/ru/*`, `CONTRIBUTING.md` |

---

## 11. Открытые решения (нужны ответы)

1. **Объём веба и desktop.** Заложен полный объём (W6–W8). Если нужен только терминал — вычеркиваем W6–W8, срок падает до ~2 месяцев.
2. **Язык системного промпта.** Русский по умолчанию (максимальная русификация) или английский промпт + русский интерфейс (обычно качество выше)?
3. **Имя бинаря.** `fh` (коротко) или `freehand` (совместимо с оригиналом)?
4. **Публичность репозитория.** Сейчас приватный; публиковать сразу или после W1?
5. **Desktop.** Tauri v2 (нативно, меньше вес) или Electron-оболочка над Rust-сервером (быстрее, но тянет Node)?
6. **Совместимость данных.** Читать существующий `~/.freehand` (сессии Python-версии) или отдельный `~/.freehand-rs`?

---

## 12. Первый шаг после утверждения

**W0 → W1, юнит `runtime/agent.py::Agent.run_turn`**:

1. `fh-core`: типы сообщений и транскрипта, сериализация один-в-один с `transcript.json`.
2. `fh-shell`: запуск `pwsh` с таймаутом и Job Object.
3. `fh-providers`: `openai-chat` с SSE и tool calls.
4. Сценарий-эталон: «создай файл и покажи его содержимое» — сравнение транскрипта Python и Rust на mock-сервере.
