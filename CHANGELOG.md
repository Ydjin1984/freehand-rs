# Changelog

## 1.2.1 — 2026-12-09

Настройки для запуска из любого каталога и честный `doctor`.

### Что вошло

| Область | Итог |
|---|---|
| Конфиги | если в дереве проекта нет `models.json`/`default-model.json`, берутся домашние `~/.freehand-rs/models.json` и `default-model.json` — `free` работает из любого каталога |
| doctor | проверка UTF-8 запускает `chcp` через `cmd`: `chcp` — это `chcp.com`, и прямой запуск по имени всегда давал «нет» |

### Проверки

- `cargo test --workspace`, `cargo fmt --all --check`, `cargo clippy -D warnings`.
- Живой запрос через DeepSeek из `C:\Users\lex66` и из каталога проекта.

## 1.2.0 — 2026-12-09

Команда `free` и установка одной строкой с GitHub.

### Что вошло

| Область | Итог |
|---|---|
| Команда | второй бинарь `free` из того же кода; справка, версия и `doctor` называют имя, которым программу запустили (`free` или `fh`) |
| Установка | `scripts/install.ps1`: скачивает релизный архив, сверяет SHA256, ставит `free.exe` и `fh.exe` в `%LOCALAPPDATA%\FreeHand\bin`, дописывает каталог в пользовательский `PATH`; параметры `-Version`, `-InstallDir`, `-FromBuild`, `-NoPath`, `-Force`. Для приватного репозитория качает через `gh`, иначе прямой ссылкой |
| Установка одной строкой | `irm https://raw.githubusercontent.com/Ydjin1984/freehand-rs/main/scripts/install.ps1 \| iex` |
| Релиз | workflow `.github/workflows/release.yml` на тег `v*`: сборка, тесты, архив `free-windows-x86_64.zip`, SHA256 и публикация в Releases |
| Упаковка | `scripts/package.ps1` кладёт оба бинаря и пишет контрольную сумму рядом с архивом |

### Проверки

- `cargo build --release`, `cargo test --workspace`, `cargo fmt --all --check`.
- Установка из локальной сборки и запуск `free` из каталога вне репозитория.

## 1.1.0 — 2026-12-09

Меню модели, числа контекста, перетаскивание файлов, статус вызова, таблицы.

### Что вошло

| Область | Итог |
|---|---|
| Модели | `/model` без аргумента открывает список моделей; после выбора — меню уровня мышления (`по умолчанию`/`low`/`medium`/`high`) |
| Шкала контекста | внутри шкалы по центру `использовано / доступно` (`330 000 / 1 000 000`), разряды через пробел |
| Файлы | перетащенные файлы: картинки — вложением, остальные — ссылкой `@путь`; пути в кавычках и `file:///` поддержаны |
| Лента | успех — зелёный `+` и слово `ok`, ошибка — красный `!` и красный суффикс; клик по строке вызова раскрывает полную команду и вывод |
| Markdown | таблицы рисуются рамками с выравниванием колонок; кодовые блоки не переносятся, схемы сохраняют выравнивание |
| Состояние | последняя модель, уровень мышления, thinking, vim, мышь и тема сохраняются в `config.json` каталога данных |
| Сжатие контекста | порт `runtime/compaction.py`: скользящая сводка разговора по порогу и при переполнении окна, ключ `compaction` в `config.json` (по умолчанию выключен), события `compaction_started`/`compaction`/`compaction_failed` |
| Сборка | clippy `-D warnings` на 1.99: `is_multiple_of`, `div_ceil` в `fh-core`; исправлен `bold`, затенённый параметром в таблице Markdown |
| Контекст модели | `<mcp_servers>` вместо `<mcp>` и порядок «skills → MCP» как в оригинале; маркер усечения файла инструкций, чтение не-UTF-8 без потери, skills: дедупликация по имени, `disable-model-invocation`, склеенные описания, локальная дата и версия ОС |
| Инструмент | схема как в оригинале: обязательный `description`, `additionalProperties: false`, `timeout_s` 1–86400; результат — слитый вывод и хвост `[exit N, X.Xs]` / `[killed after Ns timeout]`; ошибки аргументов дословно; пустой ответ модели — 3 попытки, затем ошибка |
| Статусы | `stopped_max_turns`, `context_full` и другие остановки — не ошибка: событие `stopped`, код выхода 0 (1 только у лимита подписки); `max_turns` по умолчанию 1000 |
| Вывод команд | полный вывод пишется в `outputs/tNNN_cK.txt` сессии, усечённый текст для модели ссылается на файл; отмена не показывает модели вывод прерванной команды и закрывает вызов пометкой |
| MCP | рукопожатие как в оригинале: 2025-06-18, 
otifications/initialized и на HTTP, заголовок MCP-Protocol-Version |
| Правка транскрипта | правка 	ranscript.json читается до своей записи (и в форме {"items": …}, и массивом), хвост текущего хода дописывается, модель получает ноту (N -> M items…); системный промпт не теряется |
| Возобновление | вызовы без результата закрываются NO_RESULT сразу после сообщения ассистента, модели добавляется нота — транскрипт после падения остаётся валидным |
| Стоимость | статусная строка показывает `\| $0.12` по `pricing` модели; `--max-cost` останавливает прогон статусом `stopped_max_cost` |
| Повторы | политика оригинала: до 4 попыток, пауза `0.2·2^n`, `Retry-After` до 120 с; 5xx и 408/409 повторяются, 429 — только с советом сервера; `NON_RETRYABLE_CODES` и переполнение контекста не повторяются; обрыв потока до первого текста повторяется до 5 раз |

### Проверки

- 180 тестов, 19 снимков TUI; интеграционный тест сжатия на mock-провайдере.
- fmt, clippy `-D warnings`, release-сборка.

## 1.0.0 — 2026-12-09

Первый публичный релиз FreeHand Rust: Windows-порт Freehand 0.1.3 на Rust.

### Что вошло

| Область | Итог |
|---|---|
| Ядро | агентный цикл, транскрипт, сессии, SSE, tool calls, Job Objects |
| Провайдеры | OpenAI Chat, Anthropic Messages, OpenAI Responses HTTP |
| TUI | Markdown-рендер, меню, мышь, клики по файлам, Vim, 25 команд оригинала |
| CLI | 15 верхних подкоманд: doctor, models, status, skills, stats, check, trace, gc, login, logout, update, mcp, sessions, plan, undo |
| MCP | HTTP и stdio: tools, resources, prompts, read/get |
| Метр | usage, cached, cost по pricing |
| Конфиги | models.json, default-model.json, model-config.json, settings.json, mcp.json, auth.json |

```mermaid
flowchart LR
  A["fh CLI / TUI"] --> B["fh-core"]
  B --> C["fh-providers"]
  B --> D["fh-shell"]
  B --> E["fh-store"]
  A --> F["MCP HTTP/stdio"]
  C --> G["Chat / Anthropic / Responses"]
```

### Известные ограничения

- Нет Responses WebSocket, Copilot, Bedrock/Azure/Vertex.
- Нет `fh acp` и `fh web`, desktop/workbench.
- MCP: нет sampling/roots/elicitation.
- Диктовка через SendInput/TSF в консоль не принимается; работает вставка из буфера.
- `Ctrl-Z` на Windows не приостанавливает процесс.

### Проверки

- 103 теста.
- fmt, clippy `-D warnings`, MSRV 1.88, release-сборка.

