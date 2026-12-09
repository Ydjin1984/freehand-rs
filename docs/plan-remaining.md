# План остатка до 100% паритета

Состояние на 2026-12-09, после 22 раундов. Закрыто и покрыто тестами: сжатие контекста (кроме `cap`), сборка контекста, контракт инструмента, статусы цикла, стоимость, повторы, транскрипт, отмена, значительная часть MCP, ноты промпта. Срез — в [parity.md](parity.md#срез-2026-12-09-что-закрыто-в-этой-сессии).

Ниже — блоки в порядке «цена / эффект». Каждый самодостаточен для отдельной сессии: эталон, файлы, критерий приёмки.

## 1. Сжатие: `cap` выхода сводки и учёт usage

**Эталон:** `agent.py:1422-1437` (`cap = min(max_output_tokens, window - est - 1024)`, `request_extra` без tools/tool_choice/...), `self.account(resp)`.

| Что | Где | Критерий |
|---|---|---|
| Лимит выхода для запроса сводки | `fh-providers`: новый `ChatClient::with_max_tokens(u32)` → тело запроса получает `max_tokens`/`max_output_tokens` | запрос сводки несёт лимит, обычный — нет |
| `request_extra` не протекает в сводку | `fh-core::compact_context` | в теле сводки нет `tools`, `tool_choice`, `response_format` |
| Usage сводки в метре и стоимости | `compact_context` возвращает израсходованное; `run_task_with` добавляет к `input/output/cached` и `cost_usd` | статусная строка после сжатия учитывает токены сводки |

## 2. `progress_updates` — напоминание модели о прогрессе

**Эталон:** `runtime/progress.py` (`PROMPT` 9 строк, `REMINDER`), `agent.py:1687,1707-1712` (напоминание вставляется в ход), `session.py:557` (в интерактивной сессии включено по умолчанию).

| Что | Где | Критерий |
|---|---|---|
| Тексты `PROMPT`/`REMINDER` и `Reminder` | **сделано**: `crates/fh-core/src/progress.rs`, 5 тестов | — |
| Вставка `PROMPT` в системный промпт при `progress_updates` | **сделано**: `run_task_with`, настройка в `config.json`, TUI включён | — |
| Напоминание в ходе | **сделано**: после инструментов перед статусом | — |

## 3. Steering и очередь внутри хода

**Эталон:** `agent.py:828-868` (`queue_message`, `steered`, `unqueue`, `take_pending`, `take_inbox`), `1698-1701`.

| Что | Где | Критерий |
|---|---|---|
| Приём сообщения во время прогона | **сделано**: `fh_core::Steering` в `AgentConfig`, дренаж в начале хода | живой тест: текст попал в транскрипт |
| Кнопка TUI | **сделано**: Enter во время прогона кладёт текст в `Steering` | текст уходит в ближайший запрос |`n| Снятие из очереди (`unqueue`) | **сделано**: `Steering::remove`/`take_last`, ↑ в TUI | отзыв до дренажа |

## 4. MCP: управление серверами и демон

**Эталон:** `mcp.py:44,272-421`, `cli.py:836-870,1247-1263`, `mcp.py:57-60,74-75`.

| Что | Где | Критерий |
|---|---|---|
| `mcp add NAME [--url/--header/--env/--persistent] [-- COMMAND…]` | `fh-cli`: `enum McpCmd` (:202), диспетчер `McpCmd::List` (:335), конфиг — `mcp.json` в cwd (`mcpServers`) | сервер появляется в `fh mcp list` и работает |`n| Заготовка | `mcp_config_path()` + `mcp_add`/`mcp_remove` через `fh_store::atomic_write` | пишется `{"mcpServers":{name:{url}}}` или `{command,args}` |
| `mcp remove NAME` | там же | удаление, код 1 при отсутствии |
| `--persistent` + `_daemon` | процесс-демон на AF_UNIX-сокете, idle 300 с | второй вызов не поднимает сервер заново |
| `${VAR}` в `env` | сделано | — |
| Серверы из `~/.freehand-rs/config.json` (`mcp_servers`) | `fh-store::Workspace` | домашний конфиг читается наравне с `mcp.json` |
| Медиа и `structuredContent` в ответе | `mcp.py:424-456` | картинка сохраняется в файл, путь печатается; пустой текст → `structuredContent` |

## 5. ACP v1

**Эталон:** `acp.py` (407 строк), `acp_mcp.py` (294), `cli.py:1275,910-915`.

Подкоманда `fh acp`: NDJSON-транспорт поверх stdio, `initialize`, `session/new|load|prompt|cancel`, `session/update` с backpressure, коды ошибок, лимит 16 МиБ. Приватные MCP-подключения от ACP-клиента — вторым шагом.

## 6. Hooks и пользовательские команды

**Эталон:** `hooks.py` (96), `usercommands.py` (92), `ui.py:1721`.

| Что | Критерий |
|---|---|
| `on_session_start`, `pre_bash`, `post_bash`, `post_turn` из `config.json` | `pre_bash` с ненулевым выходом блокирует команду, причина уходит модели |
| `~/.freehand-rs/commands/NAME.md`, `<repo>/.freehand/commands/NAME.md`, `$ARGUMENTS` | команда доступна в TUI и headless |
| `!command` — локально, модели не уходит | в транскрипте нет команды |

## 7. Web, desktop, workbench

**Эталон:** `server.py`, `control.py`, `web/` (~12,6 тыс. строк JS/CSS), `desktop/` (Electron), `workbench.py`.

Крупнейший блок: требует отдельного плана и, вероятно, отдельного крейта `fh-web` (loopback, проверка Host/Origin, токен доступа, защита маршрутов файлов и PTY). В текущей архитектуре точки входа готовы: `fh-core` уже отдаёт события и статусы, `fh-store` — сессии и снапшоты.

## Порядок работ

1. `progress_updates` + `cap`/usage сжатия — закрывают оставшиеся model-visible расхождения.
2. Steering — последнее поведение цикла.
3. `mcp add/remove` и домашний конфиг серверов; демон — по необходимости.
4. Hooks и пользовательские команды.
5. ACP.
6. Web/workbench/desktop — отдельный этап с собственным планом и приёмкой.
