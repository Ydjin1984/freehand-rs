# Changelog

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
| Стоимость | статусная строка показывает `\| $0.12` по `pricing` модели; `--max-cost` останавливает прогон статусом `stopped_max_cost` |
| Повторы | политика оригинала: до 4 попыток, пауза `0.2·2^n`, `Retry-After` до 120 с; 5xx и 408/409 повторяются, 429 — только с советом сервера; `NON_RETRYABLE_CODES` и переполнение контекста не повторяются; обрыв потока до первого текста повторяется до 5 раз |

### Проверки

- 155 тестов, 19 снимков TUI; интеграционный тест сжатия на mock-провайдере.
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

