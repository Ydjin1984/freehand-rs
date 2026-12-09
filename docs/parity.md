# Паритет с оригиналом Freehand

Аудит на 2026-12-08, обновлён 2026-12-09. База: `upstream/`, Freehand **0.1.5**, commit `50ffa8842478ff61982d1b2b543fe8486412566c` (2026-12-09). Порт — 1.4.0.
Метод: разбор `src/freehand/`, `docs/usage.md`, `docs/config.md`, `pyproject.toml` и запуск `freehand --help`; наш порт — по коду, `fh --help`, тестам и живым прогонам.

Детальные построчные аудиты по подсистемам (со ссылками `путь:строка` с обеих сторон):

| Отчёт | Что разобрано |
|---|---|
| [audit/runtime.md](audit/runtime.md) | агентный цикл, tool_specs, повторы, транскрипт, статусы |
| [audit/context.md](audit/context.md) | `<environment>`, `context_block`, skills, `prompt.md`, hooks |
| [audit/mcp.md](audit/mcp.md) | MCP (stdio/HTTP), ACP, профили подключений |

## Закрыто в 1.4.0 (ядро агента)

| Область | Оригинал | Порт |
|---|---|---|
| Промпт | `prompt.md`, включая `{image_part}` для картинок | `prompt.md`, формат по API провайдера |
| Инструмент | схема, описание, ошибки аргументов, результат, `out/` | совпадает (оболочка — `shell`/pwsh) |
| Статусная строка хода | turn/context/tokens/cost/elapsed | совпадает |
| Повторы, пустой ответ, отменa, NO_RESULT | как в оригинале | совпадает |
| Сжатие контекста | `compaction.py` | совпадает, включая архив и события |
| Steering и прогресс | очередь сообщений, напоминания | совпадает |
| Пользовательские команды | `usercommands.py` | `commands.rs`: `/init`, `/review`, файлы, скиллы, `$ARGUMENTS` |
| Хуки | `hooks.py`: 4 события, блокировка `pre_bash` | `hooks.rs`: то же, из `config.json` |
| CLI | `-c`, `--fork`, `--effort`, `-p -` | добавлены |
| MCP | HTTP/stdio, persistent, add/remove | есть |

## Короткий ответ

Полного паритета нет. Из 13 крупных групп ни одна не закрыта полностью: 10 частично, 3 не начаты.
По объёму: оригинал — ~19,4 тыс. строк Python + ~12,6 тыс. JavaScript, 147 тестовых файлов и 1315 тестовых функций; порт — ~17,9 тыс. строк Rust и 180 тестов.

Главное, чего не хватает для поведения «как оригинал»:

1. Контекст первого сообщения: environment, `AGENTS.md`/`CLAUDE.md`, skills, MCP-нота и `/trust` уже есть; расходятся детали (см. ниже).
2. Статусная строка после хода (turn, context, tokens, cached, cost, elapsed) — формат совпал, кроме цены: в ядре нет расчёта стоимости.
3. Провайдеры: Responses WebSocket, Copilot, Bedrock/Azure/Vertex; Responses HTTP, Anthropic Messages и OpenAI Chat уже есть.
4. MCP HTTP и stdio уже есть (list/tools/call/resources/prompts); `mcp add`/`remove`, `--persistent` и ACP — нет.
5. Веб-интерфейс, desktop, workbench (файлы, git, терминалы) — нет.
6. TUI-команды и клавиши: 21 команда и часть клавиш, включая `Ctrl-Z`, `Esc Esc`, `!`-команды.
7. Экспорт, статистика, gc, trace, fork, rename, удаление сессий — частично.

## Сжатие контекста: сделано

`compaction` портирован из `runtime/compaction.py` в `crates/fh-core/src/compaction.rs` и включён в цикл:

| Что | Где | Проверка |
|---|---|---|
| `PREFIX`/`SUFFIX`/`SYSTEM`/`FORMAT`/`SPLIT_FORMAT`, `validate`/`settings`/`threshold`/`estimate`/`fingerprint`/`prepare`/`serialize`/`prompt`/`overflow` | `compaction.rs` | 12 юнит-тестов |
| Триггер по порогу и принудительно после «контекст не помещается» | `lib.rs`, `compact_context`/`recall_after_overflow` | `tests/compaction.rs` на mock-провайдере |
| Настройка `compaction` в `config.json` (по умолчанию выключена) | `fh-store/src/config.rs`, `fh-cli`, `fh-tui` | запись/чтение, отказ при неверном значении |
| События `compaction_started`/`compaction`/`compaction_failed` | `fh-core/src/events.rs` | NDJSON и строка в TUI/CLI |

Чего в сжатии ещё нет против оригинала: ограничение выхода запроса сводки (`cap`), защита `transcript_sha` от параллельной правки, архив сводок есть; остались `cap` выхода сводки и учёт usage сводки в метре.

## Инструмент: контракт вызова

Схема и результат приведены к оригиналу:

| Что | Оригинал | Порт |
|---|---|---|
| Схема | `command` без описания, `timeout_s` = «seconds before the command is killed», `description` с инструкцией, `required: [command, description]`, `additionalProperties: false` | то же; `shell` вместо `bash`, описание называет pwsh |
| Ошибки аргументов | `unknown tool {name}`, `… arguments are not valid JSON (…)`, `… arguments must be a JSON object; nothing was run`, `… missing or invalid argument(s) command; nothing was run. Received: …`, `timeout_s must be a number of seconds; nothing was run`, `timeout_s must be between 1 and 86400 seconds, got N; the command was not run` | дословно, с `shell:` вместо `bash:` |
| Результат | слитый stdout+stderr, `truncate_middle(40000)`, хвост `[exit N, X.Xs]` или `[killed after Ns timeout]` | то же (слияние — конкатенация потоков: порядок между ними не гарантирован) |
| Пустой ответ модели | 3 попытки с паузой 200 мс, затем статус `error` «no final answer was received» | то же |

| Файл полного вывода | `out/tNNN_cK.txt` = `$ cmd` + весь вывод; маркер `…[N chars truncated; full output: PATH]…` | `<сессия>/outputs/tNNN_cK.txt`; захват до 1 МиБ на поток, модели — 40 000 символов со ссылкой на файл |
| Отмена | результат прерванной команды модели не показывается; открытые вызовы закрываются `[interrupted by the user before this finished]`, нота «the user interrupted your previous turn» | то же |

Ещё расходится: `out/` не попадает в экспорт сессии, стриминг вывода на экран во время выполнения (`observe("tool_start", output=…)`).

## Статусы прогона

Остановка условием — не ошибка: `AgentError::Stopped` с `RunStatus` (`stopped_max_turns`, `context_full`, `stopped_max_cost`, `stopped_usage_limit`, `stopped_refusal`) и событием `stopped` в NDJSON. Код выхода headless — 0 у всех, кроме `stopped_usage_limit` (1), как `return 1 if status in ("error", "stopped_usage_limit") else 0` в оригинале. `max_turns` по умолчанию 1000, `--max-cost` останавливает прогон по `stopped_max_cost`.

Осталось: `stopped_refusal` (разбор отказа классификатора), `progress_updates`, длинные тарифы (`LONG_CONTEXT_ABOVE`).

## Важное ограничение

Оригинал не запускается на Windows нативно: `freehand` завершается сообщением «Freehand does not run natively on Windows yet (it requires POSIX bash)». Паритет W1 проверялся через WSL (фикстура `tests/parity/python.jsonl`, версия 0.1.3). Наш порт сознательно меняет среду: PowerShell 7 + Job Object вместо `bash -lc`; это требование порта, а не расхождение поведения модели.

## Сводка по группам

| Группа | Оригинал | У нас | Статус |
|---|---|---|---|
| Цикл, инструмент, транскрипт | один `bash`, правки транскрипта между ходами, отмена | `shell`/PowerShell, правки между ходами, отмена, Job Object | частично: нет статусной строки, изображений, retry |
| Контекст первого сообщения | environment + AGENTS/CLAUDE + skills + MCP | environment + AGENTS/CLAUDE + skills + `<mcp>` | частично |
| Метр, стоимость, лимиты | токены, cached, cost, context window, max_cost | usage, cached, cost по `pricing` в статусной строке, шкала, `--context-window`, `--max-cost` | частично |
| Сессии | create/resume/fork/rename/export/rm/stats/gc | create/resume/import/undo | частично |
| TUI | 20 клавиш, 25 слэш-команд, `!`/`@` | основные клавиши, 4 команды | частично |
| CLI | 15 подкоманд, `-c`/`--resume`/`--fork`/`--effort` | 6 подкоманд (doctor, models, mcp, sessions, plan, undo) | частично |
| Провайдеры и вход | Responses, Chat, Anthropic, Copilot + Bedrock/Azure/Vertex; OAuth/ключи | Chat + Anthropic + Responses HTTP, ключ из env | частично |
| MCP | `freehand mcp`, серверы из конфига, tools/call | HTTP + stdio tools/resources/prompts и read/get, `<mcp>`-нота | частично |
| ACP | ACP v1 over stdio | нет | нет |
| Skills, команды, hooks, trust | SKILL.md, `/NAME`, `~/.freehand/commands`, pre/post hooks, trust | skills в контексте, `/trust`; команд и hooks нет | частично |
| Web, desktop, workbench | HTTP+SSE UI, Electron, файлы/git/PTY | нет | нет |
| Экспорт, stats, gc, trace | HTML/Markdown, токены, очистка, trace запросов | нет | нет |
| Сборка и обновление | uv/pip, install.sh, desktop installers, `update` | ZIP + скрипт | частично |

## CLI: что есть и чего нет

Оригинал (`freehand --help`): `login, logout, status, models, sessions, trace, skills, mcp, acp, web, stats, doctor, gc, update, check` — 15 подкоманд.
У нас: `doctor`, `models`, `status`, `skills`, `stats`, `check`, `trace`, `gc`, `login`, `logout`, `update`, `mcp`, `sessions`, `plan`, `undo` — 15 верхних подкоманд; `plan` и `undo` — наши дополнения.

| Есть у нас | Чего нет |
|---|---|
| `fh -p`, `--json`, Chat + Anthropic, `check`, `login`/`logout`, `models --sync` | — |
| `models.json`, `default-model.json`, `--api-base`, `--model`, `--api-key-env` | цены, выбор модели в TUI, `models --sync` |
| `--session` (alias `--resume`), `--no-session` | `-c` (последняя сессия), `--fork`, `--effort`, `-p -` (stdin) |
| `sessions list/show/import/export/rm` | `--all`, `--limit` |
| `doctor`, `undo`, `models`, `status`, `skills`, `stats`, `check`, `trace`, `gc`, `login/logout`, `update`, `sessions export/rm`, `mcp` | `acp`, `web` |

## TUI: клавиши и команды

Клавиши оригинала: Enter, ↑/↓, Ctrl-R, Ctrl-F, Alt-↑/↓ (Ctrl-↑/↓), End, Alt-P, Ctrl-L, Alt+Enter/Ctrl-J, Ctrl-G/Ctrl-X Ctrl-E, Ctrl-Z, Esc/Ctrl-C, Esc Esc, Ctrl-V, Ctrl-O, PgUp/PgDn, Ctrl-D, `?`.
Все клавиши оригинала покрыты; на Windows `Ctrl-Z` (suspend) показывает явную подсказку:

| Нет | Что делает в оригинале |
|---|---|

Команды: у оригинала 25 (`/model`, `/effort`, `/thinking`, `/theme`, `/resume`, `/init`, `/review`, `/context`, `/skills`, `/diff`, `/undo`, `/copy`, `/fork`, `/vim`, `/mouse`, `/export`, `/status`, `/usage`, `/new`, `/rename`, `/mcp`, `/login`, `/logout`, `/help`, `/quit`).
У нас 28: все 25 команд оригинала плюс `/trust`, `/elevate`, `/exit` (итого 28 записей). `@`-файлы, `!`/`!!` и `Esc Esc` уже есть; нет автодополнения слэш-команд и пользовательских команд.

## Модельный контекст

Оригинал перед первым сообщением собирает `<context>`:

- `<environment>`: cwd, ОС, shell, дата, git root;
- `<user_instructions>`: `$FREEHAND_HOME/AGENTS.md`;
- `<project_instructions>`: `AGENTS.md` от корня репозитория до cwd (или `CLAUDE.md`);
- `<skills>`: имя, описание и путь каждой skill;
- `<mcp_servers>`: имена серверов и команды `fh mcp`.

Порт повторяет порядок и тексты: `environment` → инструкции → `<skills>` → `<mcp_servers>`, усечение файла помечается `…[truncated; full file: …]`, не-UTF-8 читается с заменой, skills дедуплицируются по имени (проектный заменяет личный), `disable-model-invocation` прячет skill от модели, склеенные описания (`>`, `|`, продолжение отступом) читаются, порядок — обход каталогов, а не алфавит.

Что ещё расходится:

| Что | Оригинал | У нас |
|---|---|---|
| ОС в `<environment>` | `platform.release()` (`Windows 10`), `platform.machine()` (`AMD64`) | `Windows 10` и `PROCESSOR_ARCHITECTURE`; для Linux/macOS приблизительно |
| Дата | локальная | локальная (`time::OffsetDateTime::now_local`), UTC при отказе |
| Доверие | по папке, решение запоминается | глобально (`trust`), по умолчанию доверять всему |
| MCP-список | из `~/.freehand/config.json` (`mcp_servers`) | из `mcp.json` репозитория (`mcpServers`) |
| Промпт | `INTERACTIVE_NOTE` в интерактивной сессии; `DISPLAY_NOTE`, `progress_updates` | есть `INTERACTIVE_NOTE`; остальных нет |

## Что уже паритетно

| Что | Подтверждение |
|---|---|
| Цикл `turn_started → tool_start → tool_end → text → result` на mock | `tests/parity`, фикстура 0.1.3, `compare.js` |
| `shell` вместо `bash` и Job Object на Windows | `fh-shell`, отдельные тесты; осознанное отличие порта |
| Сессии, атомарная запись, resume, undo, импорт Python-сессии | W2, §13, 8 тестов store |
| TUI: лента веток, две линии, шкала, снимки 80/120/160, ru/en, ASCII | W3, 48 тестов TUI |
| Поиск `Ctrl-R`/`Ctrl-F`, переходы, редактор, очередь, кэш | W3, живые прогоны |
| `usage`, шкала, `--context-window`, `/model`, запись токенов | W4-срез, 180 тестов |
| Anthropic Messages: текст, инструменты, изображения | живой `deepseek-flash`: `Say OK` → `OK`, shell tool → `Get-Location` |
| `<context>`: environment, AGENTS/CLAUDE, skills, `<mcp_servers>`, `/trust` | юнит-тесты `context.rs`, живой прогон с mock: `has_context=True`, `has_project=True` |
| `[harness]` статусная строка после хода | тест parity: `[harness] turn 1`, `turn 2` |
| retry/backoff | политика оригинала: до 4 повторов, пауза `0.2·2^n` с, `Retry-After` до 120 с; повторяются 5xx, 408/409 и 429 с советом сервера или кодом `rate_limit_*`; `NON_RETRYABLE_CODES` (18 кодов) и переполнение контекста не повторяются | `fh-providers`, тесты `retryable_statuses`, `non_retryable_codes_and_overflow_stop_retries`, живые тесты 500→200 и `invalid_api_key` без паузы |
| Повтор после обрыва потока | `stream_max_retries=5`, пауза `0.2·2^n` | до 5 повторов запроса, пока модель не выдала ни текста, ни вызова; переполнение контекста не повторяется |
| Пары вызовов при возобновлении | `repair_tool_pairs`: вызов без результата закрывается `NO_RESULT` сразу после сообщения ассистента, модели добавляется нота | порт `repair_tool_pairs` + 4 юнит-теста |
| Правка транскрипта | `load_transcript_if_edited`: читает файл до своей записи, принимает и `{"items": …}`, и массив, дописывает хвост текущего хода, модели — нота `(N -> M items…)` | то же + защита системного промпта, если правка его выбросила |
| изображения: CLI `--image` и TUI `Ctrl-V` | живой запрос: `type=text`, `type=image_url` |
| MCP HTTP: `tools`/`call` + `<mcp_servers>`-нота | живой `context7`: `resolve-library-id` вернул `/tokio-rs/tokio` |`n| MCP-рукопожатие | версия протокола `2025-06-18`, `notifications/initialized` на обоих транспортах, заголовок `MCP-Protocol-Version` | `fh mcp`: то же; SSE с многострочным `data:` и выбором ответа по `id`; `Mcp-Session-Id` из `initialize` возвращается в следующих запросах; `tools/list` листается по `nextCursor` (до 50 страниц) |
| TUI UX: меню `/`, mouse scroll, клики по файлам, Shift+Enter, Ctrl-V text/image | снимки `menu_overlay`, `input_path`, `input_paste`; живой ввод |
| Markdown-рендер ответов | снимок `markdown_render`: заголовки, **жирный**, `код`, блоки, списки, цитаты, правила |

## Приоритеты, чтобы догонять`n`nИсполняемый план остатка по блокам (эталон, файлы, критерий приёмки) — [plan-remaining.md](plan-remaining.md).

| Приоритет | Работа | Оценка |
|---|---|---|
| P0 | Responses WebSocket; Responses HTTP, Anthropic, cached, cost, MCP-нота, изображения, retry/backoff, environment/AGENTS/skills и статусная строка уже есть | 1–3 дня |
| P1 | Остальные клавиши и 21 слэш-команда, `!`, `@`, fork/export/stats, `-c` | 5–7 дней |
| P2 | MCP, ACP, skills, пользовательские команды, hooks, trust | 8–12 дней |
| P3 | Web (HTTP+SSE), workbench (файлы/git/PTY), desktop | 30–45 дней |

Итого по PLAN — примерно 50–70 дней оставшейся работы, а не одна итерация. Ближайший разумный шаг — P0: без контекста первого сообщения и статусной строки порт не ведёт себя как оригинал, даже если TUI станет идеальным.

## Как перепроверить

```powershell
uv run --project upstream freehand --help          # 15 подкоманд
& .\target\release\fh.exe --help                    # 6 подкоманд
uv run --project upstream freehand --version        # 0.1.3
Get-ChildItem upstream\tests -Filter test_*.py | Measure-Object
```

Ограничение: живой прогон оригинала на этой машине невозможен (POSIX bash); сравнение поведения — через WSL и фикстуру `tests/parity`. Статический аудит не доказывает эквивалентность, он фиксирует разрыв поверхности.

## Срез 2026-12-09: что закрыто в этой сессии

Двадцать коммитов от cf1667c до 800dd56. Проверки после каждого: mt, clippy -D warnings, cargo test --workspace.

| Область | Итог | Подтверждение |
|---|---|---|
| Сжатие контекста | полный порт compaction.py, порог и force после overflow, настройка в config.json, события | 12 юнит + 2 интеграционных теста |
| Контекст первого сообщения | порядок частей, <mcp_servers>, маркер усечения, не-UTF-8, skills (дедупликация, disable-model-invocation, склейка описаний), локальная дата | 9 тестов context.rs |
| Инструмент | схема с обязательным description, dditionalProperties: false, ошибки аргументов дословно, результат «слитый вывод + [exit N, X.Xs]», 	runcate_middle | 6 юнит + 2 живых |
| Цикл | пустой ответ = 3 попытки; статусы stopped_max_turns/context_full/stopped_max_cost/stopped_refusal; стоимость в статусной строке; --max-cost | 8 живых тестов parity.rs |
| Надёжность | политика повторов (4 попытки, NON_RETRYABLE_CODES, Retry-After), повтор после обрыва потока | 4 юнит + 2 живых |
| Транскрипт | epair_tool_pairs, правка моделью до записи (load_transcript_if_edited), защита системного промпта | 4 юнит + 1 живой |
| Отмена и вывод | файл outputs/tNNN_cK.txt, отмена без результата модели, пометка прерванных вызовов | 2 живых |
| MCP | версия протокола 2025-06-18, SSE с многострочным data: и выбором по id, Mcp-Session-Id, stderr stdio, пагинация 	ools/list, ${VAR} в nv, таймаут stdio | 4 юнит-теста разбора |
| Промпт | INTERACTIVE_NOTE дословно + тест-страж | 1 юнит |

Что осталось непроверенным автотестами и требует отдельного шага: HTTP-транспорт MCP (нужен локальный сервер в тестах) и таймаут stdio (нужен параметризуемый срок).
## Остаток по областям цели (срез 2026-12-09, конец сессии)

| Область цели | Состояние | Что осталось |
|---|---|---|
| Агентный цикл | закрыт: статусы, стоимость, повторы, пустой ответ, отказ (chat), steering, progress_updates, отмена, пары вызовов | отказ для Responses/Anthropic (части efusal), stopped_usage_limit не детектируется |
| Инструмент | закрыт: схема, аргументы, формат результата, файл вывода, отмена | — |
| Сборка контекста | закрыта: порядок, <mcp_servers>, усечение, не-UTF-8, skills, дата/ОС | доверие по папке (сейчас глобальное 	rust), DISPLAY_NOTE для web |
| Сжатие контекста | закрыто полностью | — |
| MCP | рукопожатие, SSE, сессия, stderr, таймаут, пагинация, add/list/remove, домашний конфиг | --persistent/_daemon, медиа и structuredContent, call - (JSON из stdin), флаги --json/--timeout |
| Промпт / статусная строка | INTERACTIVE_NOTE, формат, $cost, тысячи | progress.PROMPT включается настройкой — сверено тестом |

Вне области цели и не начато: ACP v1, hooks, пользовательские команды, web/workbench/desktop.