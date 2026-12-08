# freehand-rs

Русскоязычный порт агентного харнеса [Freehand](https://github.com/microsoft/FreeHand) (MIT, Microsoft Research) на Rust — **нативная сборка для Windows**, без Python, WSL и Git Bash.

> Freehand даёт модели около 200 слов описания среды, один инструмент `shell` и полный контроль над собственным контекстом. Всё остальное решает модель. Портируем поведение, а не только интерфейс.

**Оригинал:** [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — Python-версия, MIT, Microsoft Research (AgentOpt series).
**Карта проекта:** [PROJECT_MAP.md](PROJECT_MAP.md) — с чего начинать любую задачу.
**План порта:** [PLAN.md](PLAN.md) — контракты, волны, сроки, критерии готовности.
**Паритет с оригиналом:** [docs/parity.md](docs/parity.md) — что уже совпадает, что частично и что ещё не начато (аудит 0.1.3).
**Конфигурация:** [docs/config.md](docs/config.md) — `models.json`, `default-model.json`, `settings.json`, `mcp.json` в корне проекта; шаблоны — в [config/](config/).
**Макет TUI:** [docs/tui-reference.md](docs/tui-reference.md) — единственный эталон интерфейса терминала (W3).
**Правила для агентов:** [AGENTS.md](AGENTS.md).

## Статус

**W0 закрыт.** Workspace `fh-core` / `fh-i18n` / `fh-cli` / `fh-providers` / `fh-shell`, локализация (ru/en), CLI, CI на Windows (stable и MSRV 1.88).

**W1 закрыт по приёмке §12.** `fh -p` получает потоковый `tool_call`, выполняет команду в `pwsh` через Job Object и возвращает результат модели; `--json` выдаёт NDJSON. Паритет с Python подтверждён прогоном на общем mock ([tests/parity](tests/parity/README.md)), таймаут и отмена завершают ребёнка и внука, ZIP собран и проверен в чистом каталоге.

**W2 закрыт по приёмке §13.** Сессии живут в `%USERPROFILE%\.freehand-rs` (`FREEHAND_HOME` переопределяет), запись атомарная, сессию нельзя открыть дважды. `fh -p` сохраняет сессию, `--session <id>` продолжает её после перезапуска. Undo возвращает изменённые, созданные и удалённые файлы, а при внешней правке отказывает с кодом 3 и перечнем. `fh sessions import` копирует Python-сессию, не трогая исходник.

**W3 в работе.** Крейт `fh-tui` (ratatui/crossterm): шапка, лента веток по `turn_id`/`call_id`, две линии вокруг ввода, строка статуса со шкалой контекста, прокрутка, отмена, `Ctrl-O`, поиск по истории `Ctrl-R`, поиск по ленте `Ctrl-F`, переходы по веткам `Alt-↑`/`Alt-↓`, внешний редактор `Ctrl-G`, вставка изображения/текста `Ctrl-V`, меню команд по `/`, прокрутка колесом, клики по файлам, `Shift+Enter`, очередь сообщений во время хода и справка `?`. Лента рисуется по видимым строкам, завершённые ветки кэшируются. Проверено в отдельном окне PowerShell: ввод с клавиатуры, `echo hi`, Ctrl-D, вывод 5000 строк за 2.2 с. `fh` без аргументов в терминале открывает интерфейс, в конвейере печатает справку. Шкала контекста получает `usage` от провайдера, если задано `--context-window`, а `/model` меняет модель следующих запросов. Снимки 80/120/160 колонок, ru/en, ASCII и без цвета — в `crates/fh-tui/tests/snapshots`; клавиши — [docs/usage.md](docs/usage.md).

**Паритет:** из 13 крупных групп оригинала ни одна не закрыта полностью: 9 частично, 4 не начаты. Контекст первого сообщения уже собирается: environment, `AGENTS.md`/`CLAUDE.md` и skills; по умолчанию `trust: always` — инструкции читаются в любой папке запуска. Остались MCP-нота, статусная строка, Responses/retry и изображения; подробности — [docs/parity.md](docs/parity.md).

**Конфиги проекта.** `fh` читает `models.json`, `default-model.json`, `model-config.json`, `settings.json` и `mcp.json` из корня; `fh models` показывает каталог и default, `fh mcp list` — серверы. Ключи не коммитятся: файлы в `.gitignore`, шаблоны — в `config/`.

**P0-срез W3/W4.** В первое сообщение добавлен `<context>`: environment (cwd, ОС, shell, дата, git root), пользовательский и проектные `AGENTS.md`/`CLAUDE.md`, список skills. Политика доверия — `/trust always|ask`, по умолчанию `always` (любая папка); настройка в `~/.freehand-rs/config.json`. После каждого хода модель получает статусную строку `[harness] turn ... | context ... | total in/out ... | elapsed`. `/elevate` перезапускает `fh` через UAC, а `"elevate": true` делает это при старте (тихого админа без службы Windows нет). Провайдер `openai-chat` присылает `usage` (`stream_options.include_usage`), метр TUI обновляет шкалу и пишет `input_tokens`/`output_tokens` в `.state/meta.json`. Окно контекста задаётся `--context-window <N>`; `Alt-P` подставляет `/model `, команда `/model <имя>` меняет модель. Изображения: `--image` в headless и `Ctrl-V` в TUI. MCP HTTP (`list/tools/call`) и `<mcp>`-нота работают; осталось: Responses по WebSocket, Anthropic, Copilot, MCP stdio, `cost`/`cached`, лимиты.

ZIP W1 собран: `dist/fh-0.1.0-x86_64-pc-windows-msvc.zip` (проверен в чистом каталоге). После W2 его нужно пересобрать (`scripts/package.ps1`): в старом архиве нет `fh sessions`, `undo` и крейта `fh-store`.

```mermaid
flowchart LR
  A["W0 каркас · готово"] --> B["W1 ядро агента · готово"]
  B --> C["W2 сессии и снапшоты · готово"]
  C --> D["W3 TUI · в работе"]
  C --> E["W4 провайдеры"]
  E --> F["W5 MCP и ACP"]
  D --> G["W6 веб"]
  G --> H["W7 workbench"]
  H --> I["W8 desktop"]
  I --> J["W9 MSI и релиз"]
```

| Волна | Что даёт | Статус |
|---|---|---|
| W0 | workspace, `fh-i18n`, CLI, CI, MSRV | готово |
| W1 | агентный цикл, `openai-chat`, инструмент `shell` на `pwsh`, `-p`/`--json` | готово |
| W2 | сессии, undo, импорт Python-сессии, каталог `.freehand-rs` | готово |
| W3 | TUI: лента веток, ввод, статус, отмена | в работе |
| W4–W5 | провайдеры, MCP/ACP | не начато |
| W6–W9 | web, workbench, desktop, установщик | не начато |

## Требования

| Что | Зачем | Обязательно |
|---|---|---|
| Windows 10/11 x64 | целевая платформа | да |
| Rust 1.88+ | только для сборки из исходников | для сборки |
| PowerShell 7 (`pwsh`) | исполнение команд модели (W1) | **да, для исполнения** |
| Доступ к провайдеру | OpenAI Chat-совместимый endpoint или `OPENAI_CHAT_API_BASE` | да |

Без PowerShell 7 справка и версия работают, а исполнение команд — нет: `fh doctor` покажет `[-] PowerShell 7`. Windows PowerShell 5.1 поддержан не будет до отдельной задачи после W1.

## Сборка

```powershell
cargo build --release
.\target\release\fh.exe --version
.\target\release\fh.exe doctor
```

Бинарь: `target\release\fh.exe`. Если `fh.exe` не в `PATH`, запускайте его из корня репозитория как `.\target\release\fh.exe` или добавьте `target\release` в `PATH`.

## Использование

```powershell
.\target\release\fh.exe --version   # версия и языки
.\target\release\fh.exe doctor      # окружение: pwsh, каталог данных, кодировка
.\target\release\fh.exe plan        # статус волн
```

Задача без интерфейса (W1):

```powershell
$env:OPENAI_API_KEY = "<ключ>"   # имя задаётся через --api-key-env
.\target\release\fh.exe -p "создай note.txt со строкой hello и покажи содержимое" `
  --api-base https://<host>/v1 --model <модель>

.\target\release\fh.exe -p "то же самое" --json   # NDJSON: turn_started, tool_started, tool_finished, text, result
.\target\release\fh.exe -p "..." --dry-run        # показать команды, не исполняя
.\target\release\fh.exe -p "..." --no-shell       # запретить исполнение
```

Сессии и undo (W2):

```powershell
.\target\release\fh.exe sessions list
.\target\release\fh.exe sessions show <id>
.\target\release\fh.exe -p "продолжай" --session <id> --api-base https://<host>/v1 --model <модель>
.\target\release\fh.exe undo --list
.\target\release\fh.exe undo                  # последний ход сессии текущего каталога
.\target\release\fh.exe undo --session <id> --force
.\target\release\fh.exe sessions import <id> --from "$env:USERPROFILE\.freehand"
```

Каталог данных — `%USERPROFILE%\.freehand-rs`, `FREEHAND_HOME` переопределяет. Запись атомарная: временный файл рядом и переименование, поэтому прерванная запись не портит прежнюю сессию. Открытую сессию держит блокировка, второй процесс получает «сессия занята». Снапшоты для undo лежат в `.freehand-rs\snapshots`; ссылки и junction в них не попадают, файлы больше 1 МиБ и служебные каталоги (`.git`, `node_modules`, `target`, `.venv`) не учитываются. При конфликте undo ничего не меняет и выходит с кодом 3; `--force` перезаписывает файлы.

## Интерфейс (W3)

В Windows Terminal (или другом настоящем терминале):

```powershell
.\target\release\fh.exe
```

Ввод — `Enter` (во время хода — в очередь), отмена — `Esc` или `Ctrl-C`, справка — `?`, поиск по ленте — `Ctrl-F`, редактор — `Ctrl-G`, `/quit` — выход, полный вывод вызова — `Ctrl-O`, прокрутка — `PgUp`/`PgDn`, выход — `Ctrl-D`. Без цвета: `NO_COLOR=1` или `--no-color`; ASCII-рамки: `--ascii`. Смена модели — `/model <имя>` или `Alt-P`; окно контекста — `--context-window <N>`. Полная таблица — [docs/usage.md](docs/usage.md), макет — [docs/tui-reference.md](docs/tui-reference.md).

Коды выхода: `0` — успех, `2` — аргументы или сессия, `3` — конфликт undo, `4` — ошибка провайдера, `5` — внутренняя ошибка.

Язык интерфейса — русский по умолчанию; переключение: `--lang en` или `FREEHAND_LANG=en`.

## Лицензия

MIT. Оригинал — © Microsoft Corporation; порт — © Ydjin1984. См. [LICENSE](LICENSE) и [NOTICE](NOTICE).
