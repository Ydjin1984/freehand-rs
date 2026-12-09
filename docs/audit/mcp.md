# Аудит паритета: MCP и ACP

Эталон: `upstream`, commit `67dfee3` (`E:\freehand-rs\upstream`, только чтение).
Порт: `crates/` (`E:\freehand-rs`).

Шкала: **S** — текст, код возврата, косметика; **M** — поведение расходится, обход есть;
**L** — транспорта/операции/контракта нет вовсе либо он несовместим.

## 0. Где это лежит

| Сторона | Файлы |
|---|---|
| Оригинал | `upstream/src/freehand/mcp.py` (464), `acp.py` (444), `acp_mcp.py` (329), `connections.py` (383), `cli.py` (1343) |
| Порт | `crates/fh-cli/src/main.rs` — `McpCmd` :197–229, диспетчер :329–347, транспорт :534–703, операции :705–989, `mcp list` :1068–1089; конфиг `crates/fh-store/src/workspace.rs` :132–160, :207, :354–400 |

ACP в порте нет ни в каком виде: единственные `jsonrpc`-строки — клиентские запросы MCP
(`crates/fh-cli/src/main.rs:590`, `:667`, `:680`, `:684`). Подкоманды `acp` в `Cmd` нет
(`crates/fh-cli/src/main.rs:329–347` — все ветки `Cmd::*`).

```mermaid
flowchart LR
  subgraph UP["upstream mcp.py"]
    UCLI["cli.py: list/add/remove/_daemon/tools/call"] --> UTR["Stdio | Http"]
    UTR --> UC["Client: init + tools/list paginated + tools/call"]
    UC --> UPERS["PersistentClient / AF_UNIX daemon"]
    UC --> UACP["Remote (acp_mcp)"]
  end
  subgraph PRT["порт main.rs"]
    PCLI["list/tools/resources/prompts/read/prompt/call"] --> PTR["stdio spawn-per-call | HTTP POST-per-call"]
    PTR --> POP["initialize + один tools/list + tools/call"]
  end
```

## 1. Подкоманды и флаги `freehand mcp`

Оригинал (`upstream/src/freehand/cli.py:1247–1274`): `list`, `add NAME [--url URL] [--header N=V] [--env N=V] [--persistent] [-- COMMAND…]`, `remove NAME`, `_daemon NAME`, `tools NAME [TOOL] [--json] [--timeout S]`, `call NAME TOOL [JSON] [--timeout S]`; `--timeout` по умолчанию 120 с (`cli.py:1273–1274`).

Порт (`crates/fh-cli/src/main.rs:197–229`): `list`, `tools SERVER [TOOL]`, `resources SERVER`, `prompts SERVER`, `read SERVER URI`, `prompt SERVER NAME [JSON]`, `call SERVER TOOL [JSON]`. Флагов нет ни у одной команды.

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 1.1 | `mcp add NAME -- COMMAND…` пишет `mcp_servers` в `~/.freehand/config.json` | нет команды и нет никакой записи конфига | `upstream/src/freehand/cli.py:836–856` / `crates/fh-cli/src/main.rs:197–229` | **L** |
| 1.2 | `mcp remove NAME`, ошибка и код 1, если имени нет | нет | `cli.py:857–863` / — | **L** |
| 1.3 | `--url URL`, `--header NAME=VALUE`, `--env NAME=VALUE` с проверкой `NAME=VALUE` (код 2) | нет флагов; заголовки только через файл `mcp.json` | `cli.py:1247–1260`, `:837–843` / `main.rs:582–588` | **L** |
| 1.4 | `--persistent`: stdio-сервер живёт в фоне между вызовами (демон на AF_UNIX, idle 300 с) | нет; процесс поднимается и убивается на каждый вызов | `mcp.py:44`, `:272–368`, `:371–421` / `main.rs:624–631`, `:687–688` | **L** |
| 1.5 | `_daemon NAME` (скрытая команда — сам демон) | нет | `cli.py:1262–1263`, `:869–870` | **L** |
| 1.6 | `tools --json`: все инструменты со схемами одним JSON | нет флага | `cli.py:1267`, `:888–889` / `main.rs:197–207` | **M** |
| 1.7 | `tools NAME TOOL`: заголовок, описание, `Input schema:` | печатает весь объект инструмента как pretty-JSON | `cli.py:890–897` / `main.rs:913–921` | **M** |
| 1.8 | `tools` без имени: `name + два пробела + первая строка описания[:160]` | `name + два пробела + всё описание` (без обрезки) | `cli.py:899–901` / `main.rs:923–927` | **S** |
| 1.9 | `call … -` читает JSON-аргументы из stdin | `-` не поддержан: `-` уйдёт в парсер JSON и даст ошибку | `cli.py:873` / `main.rs:939–947` | **M** |
| 1.10 | имя сервера валидируется `[A-Za-z0-9][A-Za-z0-9_.-]*` при `add` | добавлять нечем — валидация не нужна | `cli.py:844–846` / — | **S** |
| 1.11 | `mcp list`: `name  describe  (persistent)`, отдельная метка `ACP session server`, подсказка при пустом списке | `name  <url>`, затем описание на второй строке; у stdio-сервера url пуст → печатается имя с двумя пробелами и ничего | `cli.py:827–835`, `:63–66` / `main.rs:1068–1089` | **M** |
| 1.12 | пустой список — подсказка «No MCP servers. Add one…», код 0 | строка i18n `mcp.json не найден или пуст`, код 0 | `cli.py:832–834` / `main.rs:1071–1074`, `crates/fh-i18n/src/lib.rs:122–124` | **S** |
| 1.13 | в `list/tools/call` при `FREEHAND_SESSION` серверы подмешиваются из ACP-сессии (`acp_mcp.servers`) | нет | `cli.py:820–826` / — | **L** |
| 1.14 | есть `resources`, `prompts`, `read`, `prompt` — **сверх** эталона; докстринг говорит «asks for tools and nothing else» | добавлены четыре команды и методы `resources/*`, `prompts/*` | `mcp.py:17–18` / `main.rs:208–219`, `:705–882` | **M** |

## 2. Конфиг: откуда берутся серверы

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 2.1 | `settings["mcp_servers"]` из `~/.freehand/config.json`, раздел `mcp_servers` | `mcp.json` в корне проекта, ключ `mcpServers`; домашний каталог не читается | `mcp.py:57–60`, `cli.py:816–818` / `workspace.rs:207`, `:354–363` | **L** |
| 2.2 | `${NAME}` подставляется и в `env` stdio-сервера, и в `headers` | `${NAME}` подставляется только в `headers` HTTP; `env` передаётся как есть | `mcp.py:52–54`, `:74–75`, `:147–148` / `main.rs:582–588`, `:626` | **L** |
| 2.3 | `cwd` для процесса сервера | поля `cwd` в `McpServer` нет, процесс наследует cwd порта | `mcp.py:79` / `workspace.rs:132–160` | **M** |
| 2.4 | `_literal` / `_acp_socket` — служебные пометки (ACP-серверы без раскрытия `${}`) | нет | `mcp.py:74`, `:147`, `:416–418` / — | **M** |
| 2.5 | фильтр: сервер без `command` и без `url` отбрасывается | такого фильтра нет | `mcp.py:59–60` / `workspace.rs:364–400` | **S** |

## 3. Транспорты, рукопожатие, версия протокола

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 3.1 | Версия протокола `2025-06-18` (`PROTOCOL`) | `2024-11-05`, захардкожена в двух местах | `mcp.py:42`, `:217` / `main.rs:671`, `:697` | **L** |
| 3.2 | `clientInfo` = `{"name": "freehand", "version": __version__}` | `{"name": "fh", "version": fh_core::VERSION}` | `mcp.py:218` / `main.rs:673`, `:699` | **S** |
| 3.3 | После `initialize` шлёт `notifications/initialized` **на обоих** транспортах | только для stdio; HTTP-ветка шлёт `initialize` и сразу `tools/list` | `mcp.py:221` / `main.rs:678–681` (stdio) vs `main.rs:692–703` (HTTP) | **L** |
| 3.4 | Заголовок `User-Agent: freehand/<ver>` | не ставится | `mcp.py:155–156` / `main.rs:577–588` | **S** |
| 3.5 | Заголовок `Mcp-Session-Id`: берётся из ответа и возвращается дальше | не читается и не отправляется | `mcp.py:157–158`, `:164` / — | **L** |
| 3.6 | Заголовок `MCP-Protocol-Version`: версия, которую вернул сервер | не отправляется | `mcp.py:159–160`, `:219–220` / — | **L** |
| 3.7 | SSE: разбирает поток построчно, склеивает многострочный `data:`, выходит по нужному `id` | берёт **первую** строку `data:` из всего тела и парсит её | `mcp.py:166–181` / `main.rs:564–570` | **L** |
| 3.8 | HTTP-ошибка: `the server answered HTTP <code>: <detail 500>`, недоступность: `could not reach <url> (<reason>)` | `MCP <method>: HTTP <status>: <body>` / `MCP <method>: <reqwest error>` | `mcp.py:185–189` / `main.rs:604–608` | **M** |
| 3.9 | stderr сервера собирается (40 строк) и прикладывается к ошибке (`it said: …`) | `stderr` уходит в `Stdio::null()` — диагностика теряется | `mcp.py:83`, `:103–110`, `:118`, `:124`, `:130` / `main.rs:629` | **M** |
| 3.10 | stdio-вызов ограничен таймаутом (`receive(timeout)`), по нему ошибка/убийство процесса | блокирующее чтение строк без таймаута: зависший сервер вешает команду | `mcp.py:120–131` / `main.rs:644–662` | **L** |
| 3.11 | HTTP-таймаут = `TIMEOUT_S` (120 с), переопределяется `--timeout` | жёстко 30 с, переопределить нечем | `mcp.py:43`, `:163`, `cli.py:1273–1274` / `main.rs:595–598` | **M** |
| 3.12 | Один `Client` на команду: `initialize` один раз, дальше запросы в том же транспорте | HTTP: новый `reqwest::Client` и новый POST-сеанс на каждый запрос (initialize → отдельно tools/list) | `mcp.py:208–225` / `main.rs:595–598`, `:692–703` | **M** |

## 4. Операции протокола

| Операция | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| `initialize` | `mcp.py:217–221` | `main.rs:664–676` (stdio, id 1), `:692–703` (HTTP) — отличается версия/имя/`notifications/initialized` (3.1–3.3) | | S |
| `notifications/initialized` | `mcp.py:221` | только stdio `main.rs:678–681` | | M |
| `tools/list` | `mcp.py:251–266`, с пагинацией `cursor` до 50 страниц, отбраковка повторного курсора | один вызов `tools/list` с `{}`, `nextCursor` игнорируется | `main.rs:898–902` | **M** |
| `tools/call` | `mcp.py:268–269` | `main.rs:955–966` | | — |
| `resources/list` | не вызывается вовсе (`mcp.py:17–18`) | `main.rs:801–842` (сверх эталона) | | M |
| `resources/read` | нет | `main.rs:705–742` (сверх эталона) | | M |
| `prompts/list` | нет | `main.rs:844–882` (сверх эталона) | | M |
| `prompts/get` | нет | `main.rs:745–799` (сверх эталона) | | M |
| `ping` | `mcp.py:237–242`: на входящий запрос сервера отвечает `{"result":{}}` | входящие запросы сервера не читаются и не получают ответа (`read_id` молча пропускает чужие `id`) | `main.rs:644–662` | **M** |
| Прочие входящие запросы (sampling/roots/elicitation) | `mcp.py:239–241`: ответ `-32601 not supported by this client` | ответа нет вообще → сервер ждёт | `main.rs:647–661` | **M** |
| `notifications/*` от сервера | пропускаются циклом `mcp.py:235–244` | молча пропускаются (нет `id` → не совпадёт) | `main.rs:652–660` | S |
| ACP-«сервер в сессии» (`Remote`, сокет) | `mcp.py:416–418`, `acp_mcp.py:95–152` | нет | — | **L** |

## 5. Что видит модель и коды ошибок

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 5.1 | `result_text`: `text` как есть; `image`/`audio` декодируются из base64 и **сохраняются в файл**, печатается путь; `resource` → текст или `[resource uri]`; `resource_link` → `[resource uri]`; пусто → `structuredContent` | `text` печатается, всё остальное — `serde_json::to_string_pretty(item)`; медиа не сохраняются, `structuredContent` не обрабатывается | `mcp.py:424–456` / `main.rs:974–987` | **L** |
| 5.2 | `tools/call` с `isError: true` → код возврата 1 | всегда 0 | `cli.py:886` / `main.rs:988` | **M** |
| 5.3 | Аргументы обязаны быть JSON-**объектом**, иначе код 2 и подсказка с примером | проверки на объект нет: массив/строка пройдут дальше; код 1 | `cli.py:879–881` / `main.rs:939–948` | **M** |
| 5.4 | Невалидный JSON: `The arguments are not valid JSON (…)`, код 2 | `аргументы не JSON: …`, код 1 | `cli.py:876–878` / `main.rs:942–945` | S |
| 5.5 | Неизвестный сервер: `No MCP server is called 'x'; there are: …` или `; none is set up ('freehand mcp add').`, код 2 | `MCP-сервер не найден: x`, код 1; списка известных нет | `cli.py:864–868` / `main.rs:554–562` | M |
| 5.6 | Ошибка сервера: `<server>: <message>`, код 1 | `MCP <method>: <error object>`, код 1 | `cli.py:904–906` / `main.rs:611–613`, `:656–658` | S |
| 5.7 | Инструмента нет: `<server> has no tool 'x'; it has: a, b.`, код 1 | `инструмент не найден: x`, код 1 (перечня нет) | `cli.py:891–895` / `main.rs:914–920` | S |
| 5.8 | Пустой список: `<server> offers no tools.` | печатается пусто | `cli.py:902–903` / `main.rs:923–927` | S |
| 5.9 | Note в первом сообщении: тег `<mcp_servers>`, текст про `tools`/`tools <server> <tool>`/`call … '<JSON arguments>'`, имя команды из `own_command()` | тег `<mcp>`, текст «MCP servers are configured. List tools: fh mcp tools …», имя `fh` захардкожено | `mcp.py:459–464`, `session.py:1074` / `crates/fh-core/src/context.rs:23–32` | M |
| 5.10 | Справка `freehand --help` перечисляет mcp-команды через argparse | своя печать: 8 строк про mcp, включая `resources/prompts/read/prompt`, которых в эталоне нет | `cli.py:1247–1274` / `main.rs:398–405` | S |

## 6. ACP

`acp.py` — это **сервер ACP v1** (Agent Client Protocol, редакторы/IDE), newline-delimited JSON-RPC 2.0 по stdio
(`upstream/src/freehand/acp.py:1`, `:408–444`), запуск `freehand acp` (`cli.py:1275`, `:910–915`).

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 6.1 | Подкоманда `acp`, флаги сессии берутся из глобальных `--model/--effort/--provider/--api-base/--api-key-env` | подкоманды нет | `cli.py:910–915`, `:1192–1200`, `:1275` / `main.rs:329–347` | **L** |
| 6.2 | `initialize` → `protocolVersion: 1`, `agentCapabilities.loadSession/promptCapabilities/mcpCapabilities.http`, `authMethods: []` | ничего | `acp.py:278–290` / — | **L** |
| 6.3 | `session/new`, `session/load` (cwd, восстановление истории `replay`) | ничего | `acp.py:293–294`, `:307–357`, `:196–209` / — | **L** |
| 6.4 | `session/prompt`, `session/cancel`, поток `session/update` (`agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`) | ничего | `acp.py:86–120`, `:196–209`, `:301–305` | **L** |
| 6.5 | Коды ошибок `-32700/-32600/-32601/-32602/-32000/-32001/-32603`, защита от дублей `id` и от эха секретов | ничего | `acp.py:236–276`, `:291–292`, `:308–309`, `:317–324` | **L** |
| 6.6 | Клиентские MCP-серверы из `mcpServers` запроса: приватные коннекты, lifetime-bound, отдельная группа процессов, сокет на сессию, значения только через пайпы | ничего | `acp_mcp.py:1–5`, `:36–82`, `:155–235`, `:310–322` | **L** |
| 6.7 | Legacy SSE явно отвергается: «Only MCP stdio and Streamable HTTP are supported, not legacy SSE» | понятия нет | `acp_mcp.py:79–80` / — | **L** |
| 6.8 | Ограниченный неблокирующий stdout-writer (очередь 128, deadline 5 с на сообщение) | понятия нет | `acp.py:366–405` / — | **L** |
| 6.9 | Лимит сообщения 16 MiB, чтение stdin чанками по 64 KiB | нет | `acp.py:23`, `:429–433` / — | **L** |

## 7. `connections.py`

Это **не MCP**. Файл описывает именованные профили подключения к моделям (провайдер + `api_base` +
`api_key_env` + `gateway`) внутри `config.json`: раздел `connections`, поле `active_connection`;
плоские ключи остаются «текущим» подключением для совместимости CLI
(`upstream/src/freehand/connections.py:1`, `:18–19`, `:45–60`).

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 7.1 | `config_of`/`identity`/`label`/`materialize`/`activate`: до 100 профилей, миграция только при явной записи | понятия «профиль подключения» нет; есть один провайдер в `models.json`/`default-model.json` и ключи в хранилище | `connections.py:18–70` / `crates/fh-store/src/workspace.rs:200–214`, `crates/fh-store/src/auth.rs` | **L** |
| 7.2 | `session.CONNECTION_SETTINGS` как единый список ключей подключения | нет | `connections.py:19`, `:69` / — | M |
| 7.3 | Ошибки `WorkbenchError` через `require(..., 404)` для web/workbench | нет | `connections.py:15`, `:49–55`, `:64` / — | S |

## 8. Отсутствует полностью

1. `mcp add` / `mcp remove` и любая запись списка серверов (`cli.py:836–863`).
2. `mcp _daemon` и режим `--persistent` — постоянный stdio-сервер за AF_UNIX-сокетом с idle 300 с (`mcp.py:44`, `:272–421`).
3. ACP v1 целиком: `freehand acp`, `initialize`/`session/new`/`session/load`/`session/prompt`/`session/cancel`, нотификации `session/update`, коды ошибок (`acp.py:1–444`, `cli.py:1275`).
4. `acp_mcp.py` целиком: приватные MCP-подключения от ACP-клиента, `Remote`-клиент, `Broker`/`Slot`, воркер (`acp_mcp.py:1–329`, хук `mcp.py:416–418`).
5. Профили подключений `connections.py` (`connections.py:1–383`).
6. `Mcp-Session-Id` и `MCP-Protocol-Version` в HTTP-транспорте; корректный разбор многострочного SSE (`mcp.py:154–181`).
7. Ответы на входящие запросы сервера (`ping` → `{}`, остальное → `-32601`) (`mcp.py:237–242`).
8. Пагинация `tools/list` через `cursor` (`mcp.py:251–266`).
9. Таймаут stdio-вызова и передача stderr сервера в ошибку (`mcp.py:103–131`).
10. Сохранение медиа из `tools/call` в файл и вывод `structuredContent` (`mcp.py:424–456`).
11. Чтение аргументов `call` из stdin через `-` (`cli.py:873`).
12. Флаги `--json`, `--timeout`, `--url`, `--header`, `--env`, `--persistent` (`cli.py:1251–1274`).
13. Чтение серверов из пользовательского конфига (`~/.freehand/config.json`, ключ `mcp_servers`); порт знает только проектный `mcp.json` с ключом `mcpServers` (`mcp.py:57–60` / `workspace.rs:207`).
14. Подстановка `${VAR}` в `env` stdio-сервера (`mcp.py:74–75`).
15. `cwd` для stdio-сервера (`mcp.py:79`).

## 9. Проверено запуском

`fh mcp list` в каталоге без `mcp.json` печатает `mcp.json не найден или пуст` и возвращает `0`
(сверено с бинарём `target/release/fh.exe`), что соответствует `crates/fh-cli/src/main.rs:1071–1074`.
Автотест mcp в порте один и покрывает только чтение списка:
`crates/fh-cli/tests/config.rs:18–57`. Тестов на транспорт, `tools/call`, ошибки и коды возврата нет.
