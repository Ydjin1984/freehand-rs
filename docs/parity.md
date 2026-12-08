# Паритет с оригиналом Freehand

Аудит на 2026-12-08. База: `upstream/`, Freehand 0.1.3, commit `67dfee3a8c7e3b4bb0359d8b9a77fc909db0c3e9` (2026-12-07).
Метод: разбор `src/freehand/`, `docs/usage.md`, `docs/config.md`, `pyproject.toml` и запуск `freehand --help`; наш порт — по коду, `fh --help`, тестам и живым прогонам.

## Короткий ответ

Полного паритета нет. Из 13 крупных групп ни одна не закрыта полностью: 10 частично, 3 не начаты.
По объёму: оригинал — ~19,4 тыс. строк Python + ~12,6 тыс. JavaScript, 147 тестовых файлов и 1315 тестовых функций; порт — ~8,3 тыс. строк Rust и 103 теста. Это примерно четверть поверхности оригинала.

Главное, чего не хватает для поведения «как оригинал»:

1. Контекст первого сообщения: environment, `AGENTS.md`/`CLAUDE.md`, skills — уже есть; MCP-нота ещё нет, статусной строки нет.
2. Статусная строка после хода (turn, context, tokens, cached, cost, elapsed) — уже есть (cost при наличии `pricing` в models.json).
3. Провайдеры: Responses WebSocket, Copilot, Bedrock/Azure/Vertex; Responses HTTP, Anthropic Messages и OpenAI Chat уже есть.
4. MCP HTTP и stdio уже есть (list/tools/call); ACP, hooks и пользовательские команды — нет.
5. Веб-интерфейс, desktop, workbench (файлы, git, терминалы) — нет.
6. TUI-команды и клавиши: 21 команда и часть клавиш, включая `Ctrl-Z`, `Esc Esc`, `!`-команды.
7. Экспорт, статистика, gc, trace, fork, rename, удаление сессий.

## Важное ограничение

Оригинал не запускается на Windows нативно: `freehand` завершается сообщением «Freehand does not run natively on Windows yet (it requires POSIX bash)». Паритет W1 проверялся через WSL (фикстура `tests/parity/python.jsonl`, версия 0.1.3). Наш порт сознательно меняет среду: PowerShell 7 + Job Object вместо `bash -lc`; это требование порта, а не расхождение поведения модели.

## Сводка по группам

| Группа | Оригинал | У нас | Статус |
|---|---|---|---|
| Цикл, инструмент, транскрипт | один `bash`, правки транскрипта между ходами, отмена | `shell`/PowerShell, правки между ходами, отмена, Job Object | частично: нет статусной строки, изображений, retry |
| Контекст первого сообщения | environment + AGENTS/CLAUDE + skills + MCP | environment + AGENTS/CLAUDE + skills + `<mcp>` | частично |
| Метр, стоимость, лимиты | токены, cached, cost, context window, max_cost | usage, cached, cost по `pricing`, шкала, `--context-window`; без лимитов | частично |
| Сессии | create/resume/fork/rename/export/rm/stats/gc | create/resume/import/undo | частично |
| TUI | 20 клавиш, 25 слэш-команд, `!`/`@` | основные клавиши, 4 команды | частично |
| CLI | 15 подкоманд, `-c`/`--resume`/`--fork`/`--effort` | 6 подкоманд (doctor, models, mcp, sessions, plan, undo) | частично |
| Провайдеры и вход | Responses, Chat, Anthropic, Copilot + Bedrock/Azure/Vertex; OAuth/ключи | Chat + Anthropic + Responses HTTP, ключ из env | частично |
| MCP | `freehand mcp`, серверы из конфига, tools/call | HTTP + stdio list/tools/call, `<mcp>`-нота | частично |
| ACP | ACP v1 over stdio | нет | нет |
| Skills, команды, hooks, trust | SKILL.md, `/NAME`, `~/.freehand/commands`, pre/post hooks, trust | skills в контексте, `/trust`; команд и hooks нет | частично |
| Web, desktop, workbench | HTTP+SSE UI, Electron, файлы/git/PTY | нет | нет |
| Экспорт, stats, gc, trace | HTML/Markdown, токены, очистка, trace запросов | нет | нет |
| Сборка и обновление | uv/pip, install.sh, desktop installers, `update` | ZIP + скрипт | частично |

## CLI: что есть и чего нет

Оригинал (`freehand --help`): `login, logout, status, models, sessions, trace, skills, mcp, acp, web, stats, doctor, gc, update, check` — 15 подкоманд.
У нас: `doctor`, `models`, `status`, `skills`, `stats`, `check`, `trace`, `gc`, `login`, `logout`, `mcp`, `sessions`, `plan`, `undo` — 14 верхних подкоманд; `plan` и `undo` — наши дополнения.

| Есть у нас | Чего нет |
|---|---|
| `fh -p`, `--json`, Chat + Anthropic, `check`, `login`/`logout` | `models sync` |
| `models.json`, `default-model.json`, `--api-base`, `--model`, `--api-key-env` | цены, выбор модели в TUI, `models --sync` |
| `--session` (alias `--resume`), `--no-session` | `-c` (последняя сессия), `--fork`, `--effort`, `-p -` (stdin) |
| `sessions list/show/import/export/rm` | `--all`, `--limit` |
| `doctor`, `undo`, `models`, `status`, `skills`, `stats`, `check`, `trace`, `gc`, `login/logout`, `sessions export/rm`, `mcp list/tools/call` | `acp`, `web`, `update` |

## TUI: клавиши и команды

Клавиши оригинала: Enter, ↑/↓, Ctrl-R, Ctrl-F, Alt-↑/↓ (Ctrl-↑/↓), End, Alt-P, Ctrl-L, Alt+Enter/Ctrl-J, Ctrl-G/Ctrl-X Ctrl-E, Ctrl-Z, Esc/Ctrl-C, Esc Esc, Ctrl-V, Ctrl-O, PgUp/PgDn, Ctrl-D, `?`.
У нас есть большинство базовых, но нет:

| Нет | Что делает в оригинале |
|---|---|
| `Ctrl-Z` | suspend в shell, `fg` возвращает |
| `Ctrl-X Ctrl-E` | второй вход в редактор |
| `Esc Esc` | очистить ввод или rewind к сообщению |
| `n`/`N` в `Ctrl-F` | следующее/предыдущее совпадение |
| `Alt-P` как picker | у нас только подстановка `/model ` |

Команды: у оригинала 25 (`/model`, `/effort`, `/thinking`, `/theme`, `/resume`, `/init`, `/review`, `/context`, `/skills`, `/diff`, `/undo`, `/copy`, `/fork`, `/vim`, `/mouse`, `/export`, `/status`, `/usage`, `/new`, `/rename`, `/mcp`, `/login`, `/logout`, `/help`, `/quit`).
У нас 27: `/quit`, `/exit`, `/help`, `/model`, `/trust`, `/elevate`, `/status`, `/usage`, `/mcp`, `/skills`, `/copy`, `/diff`, `/init`, `/review`, `/context`, `/theme`, `/mouse`, `/export`, `/rename`, `/new`, `/undo`, `/resume`, `/fork`, `/effort`, `/thinking`, `/login`, `/logout`. `@`-файлы, `!`/`!!` и `Esc Esc` уже есть; нет автодополнения слэш-команд и пользовательских команд.

## Модельный контекст: самый важный разрыв

Оригинал перед первым сообщением собирает `<context>`:

- `<environment>`: cwd, ОС, shell, дата, git root;
- `<user_instructions>`: `$FREEHAND_HOME/AGENTS.md`;
- `<project_instructions>`: `AGENTS.md` от корня репозитория до cwd (или `CLAUDE.md`);
- `<skills>`: имя, описание и путь каждой skill;
- MCP-нота, если настроены серверы.

У нас `<context>` собирается: environment, пользовательский и проектные `AGENTS.md`/`CLAUDE.md`, `<skills>` и `<mcp>` для HTTP- и stdio-серверов. После каждого хода в транскрипт добавляется `[harness] turn N | context ... tokens | total in/out ... | ... elapsed` — модель её видит. Отличия: MCP stdio, `cost`/`cached` и Anthropic/Responses.

## Что уже паритетно

| Что | Подтверждение |
|---|---|
| Цикл `turn_started → tool_start → tool_end → text → result` на mock | `tests/parity`, фикстура 0.1.3, `compare.js` |
| `shell` вместо `bash` и Job Object на Windows | `fh-shell`, отдельные тесты; осознанное отличие порта |
| Сессии, атомарная запись, resume, undo, импорт Python-сессии | W2, §13, 8 тестов store |
| TUI: лента веток, две линии, шкала, снимки 80/120/160, ru/en, ASCII | W3, 48 тестов TUI |
| Поиск `Ctrl-R`/`Ctrl-F`, переходы, редактор, очередь, кэш | W3, живые прогоны |
| `usage`, шкала, `--context-window`, `/model`, запись токенов | W4-срез, 103 теста |
| Anthropic Messages: текст, инструменты, изображения | живой `deepseek-flash`: `Say OK` → `OK`, shell tool → `Get-Location` |
| `<context>`: environment, AGENTS/CLAUDE, skills, `/trust` | живой прогон с mock: `has_context=True`, `has_project=True` |
| `[harness]` статусная строка после хода | тест parity: `[harness] turn 1`, `turn 2` |
| retry/backoff на 408/429/5xx | `fh-providers`, тесты `retry_delay_is_bounded`, `retryable_statuses` |
| изображения: CLI `--image` и TUI `Ctrl-V` | живой запрос: `type=text`, `type=image_url` |
| MCP HTTP: `tools`/`call` + `<mcp>`-нота | живой `context7`: `resolve-library-id` вернул `/tokio-rs/tokio` |
| TUI UX: меню `/`, mouse scroll, клики по файлам, Shift+Enter, Ctrl-V text/image | снимки `menu_overlay`, `input_path`, `input_paste`; живой ввод |
| Markdown-рендер ответов | снимок `markdown_render`: заголовки, **жирный**, `код`, блоки, списки, цитаты, правила |

## Приоритеты, чтобы догонять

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
