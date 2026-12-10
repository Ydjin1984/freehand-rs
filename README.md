# freehand-rs

Русскоязычный порт агентного харнеса [Freehand](https://github.com/microsoft/FreeHand) (MIT, Microsoft Research) на Rust — **нативная сборка для Windows**, без Python, WSL и Git Bash.

> Freehand даёт модели около 200 слов описания среды, один инструмент `shell` и полный контроль над собственным контекстом. Всё остальное решает модель. Портируем поведение, а не только интерфейс.

**Оригинал:** [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — Python-версия, MIT, Microsoft Research (AgentOpt series).
**Карта проекта:** [PROJECT_MAP.md](PROJECT_MAP.md) — с чего начинать любую задачу.
**План порта:** [PLAN.md](PLAN.md) — контракты, волны, сроки, критерии готовности.
**Паритет с оригиналом:** [docs/parity.md](docs/parity.md) — что уже совпадает, что частично и что ещё не начато (аудит 0.1.3).
**Конфигурация:** [docs/config.md](docs/config.md) — `models.json`, `default-model.json`, `settings.json`, `mcp.json` в корне проекта; если их нет — домашние `%USERPROFILE%\.freehand-rs\models.json` и `default-model.json`. Шаблоны — в [config/](config/).
**Макет TUI:** [docs/tui-reference.md](docs/tui-reference.md) — единственный эталон интерфейса терминала (W3).
**Правила для агентов:** [AGENTS.md](AGENTS.md).

## Статус 1.5.0

Windows-порт Freehand 0.1.3 без Python, WSL и Git Bash. В 1.5.0 блок `compat` в `models.json` выключает `reasoning_effort` для локальных моделей, а ошибка провайдера из SSE приходит текстом вместо пустого ответа; в 1.2.0 программа ставится одной командой с GitHub и вызывается как `free`; в 1.1.0 — выбор модели с уровнем мышления, числа контекста в шкале, приём перетащенных файлов, статус вызова с раскрытием по клику, рендер Markdown-таблиц и сохранение последнего состояния TUI.

| Область | Что есть |
|---|---|
| Ядро | агентный цикл, транскрипт, сессии, SSE, tool calls, Job Objects |
| Провайдеры | OpenAI Chat, Anthropic Messages, OpenAI Responses HTTP |
| TUI | Markdown с таблицами, меню модели и уровня мышления, мышь, клики по файлам и вызовам, Vim, 25 команд оригинала |
| CLI | 15 верхних подкоманд, MCP HTTP/stdio, auth.json, update, trace, gc |
| Метр | usage, cached, cost по `pricing`, шкала контекста с числами |

Паритет: 10 групп частично, 3 не начаты (ACP, web/desktop/workbench, export/stats/gc/trace частично). Подробности — [docs/parity.md](docs/parity.md). Известные ограничения — [CHANGELOG.md](CHANGELOG.md).

Релизный архив: `dist\free-windows-x86_64.zip` (`scripts/package.ps1`), он же публикуется в [Releases](https://github.com/Ydjin1984/freehand-rs/releases) вместе с SHA256.

```mermaid
flowchart LR
  A["fh CLI / TUI"] --> B["fh-core"]
  B --> C["fh-providers"]
  B --> D["fh-shell"]
  B --> E["fh-store"]
  A --> F["MCP HTTP/stdio"]
  C --> G["Chat / Anthropic / Responses"]
```

| Волна | Что даёт | Статус |
|---|---|---|
| W0 | workspace, `fh-i18n`, CLI, CI, MSRV | готово |
| W1 | агентный цикл, `openai-chat`, инструмент `shell` на `pwsh`, `-p`/`--json` | готово |
| W2 | сессии, undo, импорт Python-сессии, каталог `.freehand-rs` | готово |
| W3 | TUI: лента, Markdown, меню, мышь, Vim, 25 команд | готово |
| W4–W5 | Chat/Anthropic/Responses, MCP HTTP+stdio | частично (нет Responses WS, Copilot, ACP) |
| W6–W9 | web, workbench, desktop, установщик | не начато |

## Установка (Windows, одна команда)

PowerShell:

```powershell
irm https://raw.githubusercontent.com/Ydjin1984/freehand-rs/main/scripts/install.ps1 | iex
```

Скрипт скачивает последний релиз, кладёт `free.exe` и `fh.exe` в `%LOCALAPPDATA%\FreeHand\bin` и добавляет каталог в пользовательский `PATH`. Дальше — из любого каталога:

```powershell
free              # интерфейс
free --version
free doctor
free -p "задача" --model <модель> --api-base https://<host>/v1
```

Параметры установки (запуск файлом): `-Version v1.2.0`, `-InstallDir D:\bin`, `-FromBuild` (поставить уже собранный `target\release`), `-NoPath`, `-Force`. При запуске через `iex` те же значения задаются переменными `FREE_VERSION`, `FREE_INSTALL_DIR`, `FREE_REPO`.

```mermaid
flowchart LR
  A["GitHub Release\nfree-windows-x86_64.zip"] --> B["install.ps1"]
  B --> C["%LOCALAPPDATA%\\FreeHand\\bin"]
  C --> D["PATH пользователя"]
  D --> E["free"]
```

## Требования

| Что | Зачем | Обязательно |
|---|---|---|
| Windows 10/11 x64 | целевая платформа | да |
| Rust 1.88+ | только для сборки из исходников | для сборки |
| PowerShell 7 (`pwsh`) | исполнение команд модели (W1) | **да, для исполнения** |
| Доступ к провайдеру | Chat, Anthropic или Responses endpoint; ключ в env, `models.json` или `auth.json` | да |

Без PowerShell 7 справка и версия работают, а исполнение команд — нет: `fh doctor` покажет `[-] PowerShell 7`. Windows PowerShell 5.1 поддержан не будет до отдельной задачи после W1.

## Сборка

```powershell
cargo build --release
.\target\release\free.exe --version
.\target\release\free.exe doctor
```

Бинари: `target\release\free.exe` (основное имя) и `target\release\fh.exe` — тот же код под прежним именем. Справка и версия называют ту команду, которой их запустили. Локальная установка в `PATH` без GitHub:

```powershell
.\scripts\install.ps1 -FromBuild
```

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

Ввод — `Enter` (во время хода — в очередь), отмена — `Esc` или `Ctrl-C`, справка — `?`, поиск по ленте — `Ctrl-F`, редактор — `Ctrl-G`, `/quit` — выход, полный вывод вызова — `Ctrl-O`, прокрутка — `PgUp`/`PgDn`, выход — `Ctrl-D`. Без цвета: `NO_COLOR=1` или `--no-color`; ASCII-рамки: `--ascii`. Смена модели — `/model <имя>` или `Alt-P`; окно контекста — `--context-window <N>`. Обновление из интерфейса — `/update`: скачивает последний релиз и предлагает перезагрузиться. В правом краю статуса — версия и скорость генерации (`tok/s`). Полная таблица — [docs/usage.md](docs/usage.md), макет — [docs/tui-reference.md](docs/tui-reference.md).

Коды выхода: `0` — успех, `2` — аргументы или сессия, `3` — конфликт undo, `4` — ошибка провайдера, `5` — внутренняя ошибка.

Язык интерфейса — русский по умолчанию; переключение: `--lang en` или `FREEHAND_LANG=en`.

## Лицензия

MIT. Оригинал — © Microsoft Corporation; порт — © Ydjin1984. См. [LICENSE](LICENSE) и [NOTICE](NOTICE).
