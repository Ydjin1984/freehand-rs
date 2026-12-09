# Аудит паритета: агентный цикл

Аудит только чтением. Эталон — `upstream/`, Freehand **0.1.3**, commit `67dfee3a8c7e3b4bb0359d8b9a77fc909db0c3e9`.
Порт — `crates/fh-core/src/lib.rs` (`run_task_with`), `crates/fh-providers/src/lib.rs`, `crates/fh-shell/src/lib.rs`,
`crates/fh-cli/src/main.rs`, `crates/fh-tui/src/app.rs`.

## Снимок

Рабочее дерево порта менялось **во время аудита**: `crates/fh-core/src/compaction.rs` появился в 10:48, `lib.rs`
перезаписывался пять раз (23 199 → 33 395 байт), в цикле появился второй путь сжатия после overflow. Все номера строк
ниже — на снимке 2026-12-09 **10:53**, git HEAD `994a5c9` плюс несохранённые правки параллельной работы.

| Файл порта | Байт | SHA-256 (12) | Строк |
|---|---|---|---|
| `crates/fh-core/src/lib.rs` | 33395 | `280A202BE79D` | 981 |
| `crates/fh-core/src/compaction.rs` | 34415 | `CAFFDBC6B7C4` | 885 |
| `crates/fh-core/src/events.rs` | 3474 | `B3298353A071` | 108 |
| `crates/fh-core/src/prompt.md` | 1082 | `3A67A95953D8` | 7 |
| `crates/fh-cli/src/main.rs` | 75480 | `A1DA8723E277` | 2243+ |
| `crates/fh-shell/src/lib.rs` | 20111 | `27168568641B` | 631 |
| `crates/fh-providers/src/lib.rs` | 40245 | `986B118F5CBC` | 1045 |
| `crates/fh-store/src/config.rs` | 5212 | `6C7DDE929D77` | 157 |

Рядом со строкой указан якорь (`fn shell_tool`, `let content = format!`): если файл успел сдвинуться, расхождение
ищется по якорю, а не только по номеру. Строки оригинала (agent.py, providers.py, compaction.py) стабильны — это
закоммиченный `upstream`.

Правка шла и после снимка: спустя минуту `lib.rs` был уже `7D1A8E59C438` (10:54), часть номеров сместилась на
несколько строк. Доказательство поэтому держится на якорях и на цитатах, а номера — ориентир внутри указанного снимка.

## Как устроен наш цикл на снимке

```mermaid
flowchart TD
  A["TurnStarted, turn++"] --> B{"turn <= max_turns"}
  B -- "for исчерпан" --> E1["Err(max_turns), exit 5<br/>upstream: stopped_max_turns, exit 0"]
  B --> C{"cancel?"}
  C -- да --> E2["Err(отменено), exit 5"]
  C -- нет --> D["compact_context<br/>только если cfg.compaction.enabled"]
  D --> F["client.stream(messages, tools)"]
  F -- "Err при соединении" --> G{"compaction::overflow?"}
  G -- да --> D
  F -- "Err в стриме" --> G
  G -- нет --> E3["Err(Provider), exit 4<br/>upstream: context_full"]
  F --> H{"calls.is_empty()"}
  H -- да --> I["assistant + status + write_transcript + Ok(text)"]
  H -- нет --> J["assistant+tool_calls, write 507"]
  J --> K["исполнить вызовы, tool-сообщение 604"]
  K --> L["status, write 638, read 643"]
  L --> A
```

Скелет совпадает с `run_turn` (agent.py:1689-1852): «нет вызовов → финальный ответ», статусная строка после
инструментов, правка транскрипта между ходами. Расходятся: набор состояний завершения (у нас только `Ok`/`Err`),
реакция на правку транскрипта, отмена, пустой ответ, повторы и разбор ошибок.

---

## 1. `tool_specs()` — что видит модель

### 1.1 Обязательный параметр `description` отсутствует

Оригинал (`upstream/src/freehand/runtime/agent.py:273-295`) добавляет к схеме второй **обязательный** аргумент и
учит модель, как его писать:

```
    params["properties"]["description"] = {
        "type": "string",
        "description": (
            "Required: a clear, concise description of what this command does, in active voice and in the "
            "person's language. Never use words like 'complex' or 'risk'; just describe what it does. "
            "Use plain words, not internal reasoning. Do not echo the command's text, flags or file paths: "
            "the person often reads this description without seeing the command. "
            "For simple commands (git, npm, standard CLI tools), keep it brief (about 5–10 English words, "
            "or similarly concise in the person's language): "
            "ls → 'List files in current directory'; git status → 'Show working tree status'; "
            "npm install → 'Install package dependencies'. "
            "For commands harder to parse at a glance (pipes, obscure flags, etc.), add enough context to "
            "clarify what they do: find . -name '*.tmp' -delete → 'Find and delete temporary files recursively'; "
            "git reset --hard origin/main → 'Discard all local changes and match remote main'; "
            "curl -s url | jq '.data[]' → 'Fetch JSON from URL and extract data array elements'."
        ),
    }
    params["required"].append("description")
```

У нас (`crates/fh-core/src/lib.rs:176`, `fn shell_tool`) параметра нет вообще:

```rust
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The command to run." },
                    "timeout_s": { "type": "integer", "description": "Optional timeout in seconds." }
                },
                "required": ["command"]
            }
```

Наблюдаемые следствия: модель не описывает команду словами, `arguments` в `tool_calls` всегда без `description`;
интерфейсу нечего показать человеку, кроме сырой команды; нет и `additionalProperties: false` (agent.py:315) —
лишние поля модель прислать может, и они молча игнорируются.

### 1.2 Описание инструмента: дословно

Оригинал, `_tool_specs` (agent.py:298-318), `{user}` = `root` в контейнерах (две склеенные строки, agent.py:304-306):

```
Run a bash command (bash -lc) as {user} in the workdir from config.json. Returns combined stdout+stderr and the exit code; the process group is killed after timeout_s seconds (default from config.json). For a job that should keep running, start it detached and log to a file: nohup CMD > LOG 2>&1 &  then read LOG later.
```

Параметры оригинала: `"command": {"type": "string"}` без описания; `"timeout_s": {"type": "integer", "description": "seconds before the command is killed"}` (agent.py:311-312).

У нас (`crates/fh-shell/src/lib.rs:129`, `fn tool_description`; вызывается с `ShellConfig::default()` в `run_task_with`):

```
Run a command in PowerShell 7 (pwsh) on windows. Commands run in the session working directory with the user's permissions. Use PowerShell 7 (pwsh) syntax. Set a timeout when a command may run long.
```

(`{shell_name}` = `PowerShell 7 (pwsh)`, второй `{}` = `std::env::consts::OS`, то есть `windows`; `_cfg` не используется —
описание не зависит от каталога, программы и таймаута.)

Отличия по смыслу, а не только по словам: нет «Returns combined stdout+stderr and the exit code» — и это прямо
неверно для нас, потому что мы потоки не объединяем (см. §2.1); нет совета про `nohup CMD > LOG 2>&1 &` для фоновых
задач; нет рабочего каталога из конфига; `timeout_s` назван «Optional», хотя это единственный способ изменить
таймаут по умолчанию (120 с).

### 1.3 Имя инструмента и `prompt.md`

Имя `shell` вместо `bash` — осознанное требование порта (`AGENTS.md`, правило 2), но текстовые последствия надо
держать согласованными:

| Что | Оригинал | У нас |
|---|---|---|
| `prompt.md`, строка 3 | `Tool: bash.` (`upstream/src/freehand/prompt.md:3`) | `Tool: shell (PowerShell 7 on Windows).` (`crates/fh-core/src/prompt.md:3`) |
| `prompt.md`, строка 5 | заканчивается `To view an image, add it as {image_part} to {transcript_path}; you will see it on the next turn.` | предложение про изображения **удалено** |
| `<environment>`, `shell:` | `shell: {shell} (commands run in bash -lc)` (`upstream/src/freehand/session.py:984`) | `shell: pwsh (commands run in PowerShell)` (`crates/fh-core/src/context.rs:51`) |

`{image_part}` в порте всё равно подставляется (`crates/fh-core/src/lib.rs:266` заменяет его на `(image)`), но в
промпте плейсхолдера больше нет: подстановка мертва, а модель не знает, как посмотреть изображение.

---

## 2. `run_turn()` против `run_task_with`

### 2.1 Что видит модель как результат команды

Оригинал (**agent.py:1564-1570**): один объединённый поток (`stderr=subprocess.STDOUT`, agent.py:1518), префикс
`$ {cmd}` и хвост со статусом:

```python
        prefix = f"$ {cmd}\n"
        text = text[len(prefix):] if text.startswith(prefix) else text
        ...
        shown = truncate_middle(text, int(self.cfg.get("tool_output_max_chars") or 40000), str(outfile))
        tail = f"[killed after {timeout}s timeout]" if killed else f"[exit {rc}, {dur:.1f}s]"
        return (shown.rstrip("\n") + "\n" if shown.strip() else "") + tail
```

У нас (`crates/fh-core/src/lib.rs:593`, `let content = format!`):

```
command: {command}
outcome: {kind}
exit_code: {n | null}
stdout:
{stdout}
stderr:
{stderr}
```

Модель видит другой текст (нет `$ ` перед командой, нет `[exit 0, 0.1s]`, зато есть `outcome:`/`exit_code:`), и потоки
разделены: оригинал склеивает их на уровне процесса, поэтому взаимный порядок строк сохранён, а у нас stderr всегда
после stdout. `command:` попадает в контекст дважды — в `ToolStarted` и в тексте результата.

### 2.2 Усечение и полный вывод

| | Оригинал | У нас |
|---|---|---|
| Лимит | `tool_output_max_chars`, по умолчанию 40000 символов (agent.py:212, 1568) | `output_limit: 32 * 1024` байт **на поток** (fh-shell:99), не настраивается |
| Голова/хвост | `head = limit // 2`, `tail = limit - head` (agent.py:543-545) | `head = limit / 2`, `tail = limit - head` (fh-shell:346-347) |
| Маркер | `\n…[{removed} chars truncated; full output: {full_path}]…\n` (agent.py:546-547) | `\n…\n` (fh-shell:376) |
| Полный вывод | файл `out/tNNN_cK.txt` (agent.py:1487-1488, 1505, 1540-1543); маркер называет путь, модель может дочитать | файла нет; полный вывод уходит только в `on_output` интерфейса (lib.rs:585-587) |
| Файл > 4 МБ | голова 2 МБ + хвост 2 МБ + маркер с размером (agent.py:1555-1562) | не применимо |

Модель у нас не может дочитать обрезанный вывод: в контексте нет ни числа отброшенных символов, ни пути к файлу.

### 2.3 Неверные аргументы вызова

Оригинал (`invalid_arguments`, agent.py:374-384):

```
{name}: arguments must be a JSON object; nothing was run
{name}: missing or invalid argument(s) {k}; nothing was run. Received: {json[:500]}
bash: timeout_s must be a number of seconds; nothing was run
```

и диапазон таймаута (agent.py:1501-1502):

```
bash: timeout_s must be between 1 and 86400 seconds, got {timeout}; the command was not run
```

У нас (lib.rs:524 `invalid tool arguments`; lib.rs:550 `missing required argument`):

```
invalid tool arguments: {serde error}
missing required argument: command
```

Нет эха полученных аргументов, нет фразы «nothing was run», нет проверки типа и диапазона `timeout_s`: он берётся как
`value.get("timeout_s").and_then(Value::as_u64)` (`lib.rs`, разбор аргументов вызова), поэтому строковое `"30"` молча
даёт `None`, отрицательное — `None`, а `u64::MAX` уходит в `Duration::from_secs` при вызове исполнителя — таймаут на
миллиарды лет. Такой результат ещё и помечается
`outcome: "denied"`, хотя никакой политики отказа не было.

### 2.4 Пустой ответ модели — финальный, а не ошибка

Оригинал (agent.py:1790-1806) считает пустой ответ сбоем и повторяет:

```python
            if not calls and not reply.strip() and resp.get("status") != "incomplete":
                empty_replies += 1
                ...
                if empty_replies >= 3:
                    return "error", ("the model returned no assistant text or tool calls in 3 consecutive responses; "
                                     "no final answer was received")
```

У нас (lib.rs:470, `if calls.is_empty()`) пустой `text` — финальный ответ: пишется
`{"role":"assistant","content":""}`, добавляется статусная строка, прогон возвращает `Ok("")` (lib.rs:493).
CLI напечатает пустую строку и выйдет с кодом 0 — прогон потерян без сообщения.

### 2.5 `repair_tool_pairs` / `NO_RESULT` — отсутствуют

Оригинал при старте сессии подшивает результаты вызовам, оставшимся без ответа после падения процесса
(agent.py:1618-1620 → 962-971), с текстом
`NO_RESULT = "[harness] this tool call has no result: the agent process stopped before it returned"` (agent.py:366),
нотой модели и журналом; и **ещё раз** при HTTP 400 с распознанным `UNPAIRED` (agent.py:1739-1740, regex 367-369).

У нас `repair_tool_pairs`/`NO_RESULT`/`UNPAIRED`/`open_calls` нет (поиск по `crates/*/src/*.rs` — совпадений нет).
Хуже: мы сами создаём такую ситуацию — транскрипт с `assistant.tool_calls` пишется **до** исполнения команд
(lib.rs:507), поэтому падение между 507 и 638 оставляет вызовы без результатов, а чинить их на следующем запуске
нечем: первый же запрос после resume получит 400.

### 2.6 Отказ классификатора (`handle_refusal`) — отсутствует

Оригинал (agent.py:974-993) распознаёт отказ (`resp["refusal"]` либо `part.type == "refusal"`), **ничего** из ответа
не сохраняет и завершает ход статусом `stopped_refusal` с текстом:

```
the model's safety classifier declined this turn ({category}); nothing from that response was kept or run
```

У нас разбора нет: отказ приедет как обычный текст (или как пустой текст, см. 2.4) и попадёт в транскрипт.

### 2.7 Отмена (Ctrl-C)

Оригинал: команда убивается (`os.killpg`, agent.py:1525, 1541), затем `self._check_cancel()` (agent.py:1548) —
исключение `Cancelled`, результат **не показывается** модели; открытые вызовы закрываются
`[interrupted by the user before this finished]` и нота `[harness] the user interrupted your previous turn.`
(agent.py:1669-1678).

У нас: исполнитель получает `CancellationToken` и убивает дерево (контракт порта), но результат всё равно
форматируется и кладётся tool-сообщением (lib.rs:593-608), затем пишутся статусная строка и транскрипт
(lib.rs:628-638), и только потом проверяется отмена — `Err("отменено")` (lib.rs:649-659). Пустая ветка
`if cancel.is_cancelled() && result.outcome != Outcome::Cancelled { }` (lib.rs:589-591) — мёртвый код.
Открытые вызовы не закрываются, ноты модели нет, CLI печатает `Ошибка: поток: отменено` с кодом 5
(main.rs:1529-1530).

### 2.8 Правка транскрипта моделью: порядок и формат

Оригинал читает файл **в начале итерации** (agent.py:1696) и **в середине хода, до записи** (agent.py:1843),
дописывая к правке хвост текущего хода (`load_transcript_if_edited`, agent.py:1006-1047: `self.items = items + tail`),
сообщает модели `[harness] loaded your edited transcript.json ({before} -> {len(items)} items{kept}).` (agent.py:1034),
хранит `transcript.last_good.json` и при отказе API восстанавливает его с нотой (agent.py:1729-1738).

У нас единственное чтение — **после** собственной записи (lib.rs:638 → 643), форма принимается только `Vec<Value>`
(lib.rs:228-231), ошибка разбора игнорируется молча.

```mermaid
sequenceDiagram
    participant M as Модель
    participant P as Порт
    participant U as Upstream
    Note over P: 507 write(assistant+tool_calls)
    M->>P: правка transcript.json через shell во время команды
    Note over P: 604-638 tool-сообщение + status, 638 write — правка затёрта
    Note over P: 643 read — читает собственную версию
    Note over U: 1843 read ДО записи, 1847 write — правка сохранена
```

Правка, сделанная через `shell` во время выполнения команды, теряется. Молча же игнорируется и файл в формате
оригинала: `{"items": [...]}` (dict) вместо массива.

Формат файла тоже другой:

| | Оригинал | У нас |
|---|---|---|
| Обёртка | `{"items": self.items}` (agent.py:997) | плоский массив `Value` (lib.rs:215-218, `to_string_pretty`) |
| Отступ | `json.dumps(..., indent=1)` + `\n` (agent.py:340-345) | 2 пробела, без завершающего `\n` |
| Системный промпт | **не** в транскрипте: собирается в запросе (`providers.py:913`: `messages = [{"role": "system", "content": agent.prompt}]`) | первый элемент массива (lib.rs:266-291) |
| Чтение dict-формы | принимается (agent.py:1019) | не принимается (lib.rs:228-231) |

Следствие: у нас модель может удалить или переписать системный промпт правкой транскрипта, и он исчезнет из
следующих запросов (повторно вставляется только при инициализации, lib.rs:282-288). В оригинале промпт приходит из
`prompt.md` при каждом запросе и правкой транскрипта не затрагивается.

### 2.9 Очередь сообщений и steering

Оригинал: `queue_message`/`steered`/`unqueue`/`take_pending`/`take_inbox` (agent.py:828-868); текст без картинок
уходит в живой транспорт (`steer(text)`), очередь забирается в начале итерации и вставляется в контекст до вызова
модели (agent.py:1698-1701).

У нас внутри прогона доставки нет: очередь есть только в TUI и только **между** прогонами — `app.queue(&prompt)` при
занятом агенте (app.rs:150-160, 179-186), `app.pop_queued()` после завершения прогона запускает **новый**
`start_turn` (app.rs:307-311). При ошибке очередь очищается (app.rs:312-314), у оригинала остаётся. Сообщение,
отправленное во время хода, у нас никогда не попадёт в тот же запрос.

### 2.10 Состояния завершения

Оригинал различает восемь исходов: `done`/`replied`, `error`, `stopped_max_turns`, `stopped_max_cost`,
`stopped_usage_limit`, `stopped_refusal`, `context_full` (agent.py:1691-1694, 1720-1774, 1788, 1852); код возврата 1
дают только `error` и `stopped_usage_limit` (agent.py:1637).

У нас два исхода: `Ok(text)` и `Err(AgentError)`; коды CLI — 0 / 4 (провайдер) / 5 (остальное), main.rs:1525-1530.
Достижение `max_turns` (lib.rs:663-668), отмена (lib.rs:649-659) и переполнение контекста (lib.rs:446-454) у нас
ошибка с кодом 4/5. В оригинале `max_turns` и `context_full` — статусы с кодом возврата 0 (agent.py:1637), а отмена —
исключение `Cancelled`, которое интерфейс превращает в статус `cancelled` и закрывает открытые вызовы
(`upstream/src/freehand/ui.py:1948`, `upstream/src/freehand/control.py:693`, agent.py:1669-1678).

`max_turns` по умолчанию: 1000 (agent.py:215) против 100 (`crates/fh-cli/src/main.rs:72-73`); у оригинала `null` =
без ограничения, у нас `u32` (lib.rs:310).

---

## 3. `status_line()` и `append_status`

Оригинал (agent.py:1590-1596):

```python
        cost = f" | ${m['cost_usd']:.2f}" if m.get("cost_known", True) else ""
        window = f" / {int(self.cfg['context_window']):,}" if self.cfg.get("context_window") else ""
        return (f"[harness] turn {m['turn']} | context {m['last_context_tokens']:,}{window} tokens | total in {m['input_tokens']:,} "
                f"(cached {m['cached_tokens']:,}) out {m['output_tokens']:,}{cost} | "
                f"{(now() - m['t0']) / 60:.1f} min elapsed")
```

У нас (lib.rs:884, `fn append_status`; числа и окно — правка параллельной работы, снимок 10:53):

```rust
    let note = format!(
        "[harness] turn {turn} | context {}{window} tokens | total in {} (cached {}) out {} | {:.1f} min elapsed",
        thousands(context), thousands(input), thousands(cached), thousands(output), seconds / 60.0
    );
    messages.push(json!({ "role": "user", "content": note }));
```

Совпадает: `[harness] turn N | context N / W tokens | total in N (cached N) out N | X.X min elapsed`, тысячи через
запятую (lib.rs:914, `fn thousands`), окно при `cfg.context_window` (lib.rs:898-901), канал `role: user` (у Chat
Completions в оригинале то же: `Chat.note` = `{"role": "user"}`, providers.py:808-812), момент вставки — после
инструментов и перед проверкой «ответ без вызовов», как agent.py:1845-1847.

Остаются два расхождения:

1. **Нет цены.** Сегмент `| $0.12` (agent.py:1592, 1594-1596) отсутствует: в ядре нет ни `PRICING`, ни
   `pricing_per_token`, ни `cost_usd`/`cost_known` (поиск `cost|pricing|price` в `crates/fh-core/src/lib.rs` — ноль
   совпадений). При этом `pricing` уже возится в TUI (`crates/fh-cli/src/main.rs:1273`): цена известна интерфейсу,
   но не модели.
2. **Счётчики сбрасываются каждый прогон.** У оригинала `m["turn"]`, `input_tokens`, `output_tokens`,
   `cached_tokens`, `cost_usd` живут в `self.meta` и копятся через сессию (agent.py:1702, 1372-1379), поэтому после
   resume нумерация продолжается. У нас `turn`, `input_tokens`, `output_tokens`, `cached_tokens` — локальные
   переменные цикла (lib.rs:296-301, 310), поэтому в возобновлённой сессии снова `turn 1`, а `total in/out` — только
   за текущий прогон.

Плюс: `status_line` у оригинала настраивается (`DEFAULT_CONFIG["status_line"]`, agent.py:214), у нас — только полем
`AgentConfig.status_line` (lib.rs:891); ключа в `config.json` нет (`crates/fh-store/src/config.rs:21-47`).

---

## 4. `compact_context()` и `compaction_event`

Единственный пункт, который **менялся во время аудита**: `crates/fh-core/src/compaction.rs` создан в 10:48, вызов
встроен в цикл, позже добавлен второй путь — сжатие после обрыва стрима. Ниже состояние на снимке.

### 4.1 Что уже есть

| Элемент оригинала | Оригинал | У нас |
|---|---|---|
| `DEFAULTS` (enabled=False, threshold=None, reserve=16384, keep_recent=20000) | compaction.py:13 | compaction.rs:52-74 |
| `PREFIX`/`SUFFIX` дословно | compaction.py:14-15 | compaction.rs:14-17 |
| `SYSTEM`, `FORMAT`, `SPLIT_FORMAT` дословно | compaction.py:16-34 | compaction.rs:20-42 |
| `threshold` = min(fixed, window-reserve) | compaction.py:98-104 | compaction.rs:232-242 |
| `estimate` = (символы+3)//4, image=4800 | compaction.py:116-128 | compaction.rs:271-297 |
| `context_tokens` с точной отметкой расхода | compaction.py:140-148 | compaction.rs:358-378 + `checkpoint` (lib.rs:460-467) |
| `prepare` (границы хода, незакрытые вызовы) | compaction.py:175-207 | compaction.rs:446-521 |
| `serialize`/`prompt` | compaction.py:210-248 | compaction.rs:523-607 |
| `overflow` (отличает rate limit) | compaction.py:251-261 | compaction.rs:611-643 |
| Триггер по порогу в начале хода | agent.py:1703-1704 | lib.rs:332-345 |
| Принудительное сжатие после overflow | agent.py:1721-1724 | lib.rs:350-367 (соединение) и lib.rs:428-445 (стрим) → `recall_after_overflow` (lib.rs:839) |
| События `compaction_start`/`compaction`/`compaction_failed` | agent.py:1389-1391, 1408, 1453, 1464, 1481-1483 | `Event::CompactionStarted`/`Compaction`/`CompactionFailed` (events.rs:56-80) |

### 4.2 Чего в снимке нет

1. **Сжатие недостижимо из интерфейсов.** `AgentConfig.compaction` — только `CompactionSettings::default()`
   (lib.rs:128-129, `enabled: false`); `fh-store::Config` ключа `compaction` не читает
   (`crates/fh-store/src/config.rs:21-47`), CLI и TUI его не передают (поиск `compaction` в `crates/fh-store`,
   `crates/fh-cli`, `crates/fh-tui` — ноль). У оригинала ключ читается из `config.json`:
   `DEFAULT_CONFIG["compaction"]` (agent.py:209) → `compaction.settings` (compaction.py:90-95) →
   `compact_context` (agent.py:1394-1400). Сейчас пользователь включить сжатие не может.
2. **`model_overrides` не применяются.** `validate` их принимает (compaction.rs:136-155), но `settings()` получает
   только `{"context_window": ...}` (lib.rs:704) — пары провайдер/модель накладывать не на что; у оригинала
   ключ `f"{provider}/{model}"` (compaction.py:93-94).
3. **Запрос сводки не изолирован.** Оригинал: `cap = min(max_output_tokens, window - estimate(items) -
   estimate(prompt) - 1024)`, отказ при `cap < 256` (agent.py:1422-1428), вычистка `tools/tool_choice/messages/
   input/system/instructions/max_tokens/...` из `request_extra` (1429-1435), `mid_turn_steering: off` (1434).
   У нас запрос — `system` + `user`, `client.stream(&request, &[])` (lib.rs:742-748), без ограничения выхода и без
   `request_extra`.
4. **Проверка ответа сводки слабее.** Оригинал требует `status == "completed"`, отсутствия вызовов, непустого
   текста, отсутствия `refusal`/`stop_reason == "refusal"`/`part.type == "refusal"` (agent.py:1440-1445). У нас —
   только «есть текст И нет `ToolCall`» (lib.rs:761-788): отказ классификатора пройдёт как сводка.
5. **Нет архива и защиты от гонки.** Оригинал пишет `out/compaction-NNNN-<hex>.json` с прежними items
   (agent.py:1471-1472), делает `trace.edit` (1473) и не применяет сводку, если транскрипт изменился за время
   суммаризации (`transcript_sha`, agent.py:1466-1470). У нас замена применяется сразу (lib.rs:819-821), архива нет.
6. **Расход сводки не учитывается.** Оригинал: `self.account(resp)` и восстановление `last_context_tokens`
   (agent.py:1437-1438), `meta["compaction_usage"]` (1782-1783, 1476). У нас usage запроса сводки не идёт ни в
   `usage_sink`, ни в статусную строку.

### 4.3 Переполнение без сжатия

Оригинал при overflow, если сжатие выключено или не удалось, возвращает **статус** `context_full` с текстом
`the context no longer fits the model's window{window} tokens (last request: N tokens before this turn)`
(agent.py:1721-1727; общий случай без сжатия — 1767-1773).

У нас тот же путь даёт `Event::Error` и `Err(Provider)` — код 4 и `Ошибка провайдера: HTTP 400: ...`
(lib.rs:446-454, main.rs:1525-1526).

---

## 5. Повторы, backoff, коды ошибок

| Механизм | Оригинал | У нас |
|---|---|---|
| Уровни повторов | запрос: `request_max_retries=4` (agent.py:224, 1157); стрим: `stream_max_retries=5` (agent.py:225, 1247, 1324-1336) | один уровень: `MAX_RETRIES = 2` (fh-providers:811) |
| Задержка | `RETRY_DELAY_S * 2**min(attempt,32) * uniform(0.9,1.1)`, база 0.2 с (agent.py:659-660); `retry_after` уважается как есть | `RETRY_BASE * 2^min(attempt,3)`, база 300 мс, максимум 2.4 с; `retry-after` обрезается до 5 с (fh-providers:818-830) |
| Что повторяется | 5xx (кроме `NON_RETRYABLE_CODES` и overflow), 408/409, 429 с `rate_limit`, сетевые ошибки, обрыв стрима | 408, 409, 429, 5xx (fh-providers:814-816) |
| `NON_RETRYABLE_CODES` (19 кодов: `subscription_sharing_*`, `insufficient_quota`, `invalid_api_key`, `context_length_exceeded`, …) | agent.py:80-88; проверки 1165, 1281, 1293 | нет: `insufficient_quota`/`invalid_api_key` повторяются дважды (бессмысленно, +0.9 с) |
| Обрыв стрима в середине | `StreamFailure`/`StreamInterrupted` → до 5 повторов с backoff (agent.py:1290-1303, 1324-1336) | нет: ошибка стрима сразу завершает прогон (lib.rs:446-454) |
| Отказ соединения на localhost | 3 попытки, затем текст «nothing is listening at host:port … waiting does not start a server» (agent.py:602, 605-612, 1180-1182, 1194-1200) | обычная сетевая ошибка, 2 повтора, затем «сеть: …» |
| `unbounded_connection_retries` (сеть пропала — ждать) | agent.py:226, 1314-1319 (шаг до 60 с, без предела) | нет |
| `fallback_http` (WebSocket → HTTPS) | agent.py:1128-1132, 1325-1331 | нет WebSocket-транспорта вообще |
| Текст ошибки человеку | `failure_text` (agent.py:1207-1243): 401/402/403/404/413/429/5xx → фраза и что делать; `error_detail`/`_innermost` вынимают сообщение сервиса из JSON/HTML (615-656) | `HTTP {status}: {body}`, тело обрезано 500 символами (fh-providers:174), CLI печатает `Ошибка провайдера: …` (main.rs:1525) |
| Лимит плана ChatGPT | `USAGE_LIMIT_CODE` → `stopped_usage_limit` + ссылка (agent.py:89, 1764-1766) | нет |
| `max_cost_usd` | agent.py:1693-1694, 1705-1706 | нет (ни поля, ни проверки) |
| `progress_updates`/`Reminder` | agent.py:1687, 1707-1712 | нет |
| Пустой ответ | 3 попытки (agent.py:1790-1806) | финальный ответ (см. 2.4) |

Итог: у нас есть только транспортный минимум (два повтора на 408/409/429/5xx). Слой «повторить стрим, разобрать код
ошибки, объяснить человеку, отличить overflow от rate limit» отсутствует.

---

## 6. Оценки токенов и утилиты

| Функция оригинала | Строки | Что делает | У нас |
|---|---|---|---|
| `estimate_tokens(t0, before, after)` | 409-416 | оценка контекста **после правки**, изображения по `IMAGE_TOKENS_EST = 1500` | нет |
| `text_size` | 390-406 | JSON-символы без base64 картинок + число картинок | нет |
| `viewed_images` | 479-503 | что модель добавила в контекст как изображение | нет |
| `strip_image_parts` | 505-521 | замена отвергнутых картинок текстовым маркером | нет |
| `strip_reasoning_items` | 524-529 | удаление reasoning-элементов | нет |
| `truncate_middle` | 540-547 | середина с числом отброшенных символов и путём | нет; есть только `truncate_preview` (lib.rs:207-213, 300 символов для UI-события) |

Следствия:

1. Модель не получает нотификаций о правке транскрипта: у оригинала `[harness] loaded your edited transcript.json
   (12 -> 9 items).` (agent.py:1034) плюс оценка в журнале (`tokens_before`/`tokens_after_est`, agent.py:1038-1047).
   У нас правка принимается молча (lib.rs:643-647).
2. Отвергнутая API картинка у оригинала вычищается, и прогон продолжается (agent.py:1741-1754, маркер
   `IMAGE_REMOVED`, providers.py:202, 844-856). У нас вычищать нечего: `ImageInput` живёт только в первом сообщении
   (lib.rs:867-881); если API её отверг, каждый следующий запрос падает одинаково, лечится только новой сессией.
3. Reasoning-элементы у нас не сохраняются и не чистятся (chat-провайдер читает только `content` и `tool_calls`,
   fh-providers:774-804), поэтому сценарий «после смены модели старый reasoning невалиден» не воспроизводится — но и
   паритета тут нет.
4. `compaction::estimate` (символы/4, image=4800) — единственная оценка в порте, и она не публикуется ни в
   статусную строку, ни в события.

---

## 7. Сводка расхождений по важности

| # | Что в оригинале | Что у нас | Файл:строка (оригинал → порт) | Работа |
|---|---|---|---|---|
| 1 | Пустой ответ = сбой, 3 попытки, затем `error` | пустой ответ = финальный `Ok("")` | agent.py:1790-1806 → lib.rs:470-493 | S |
| 2 | Правка транскрипта читается до записи, хвост дописывается, модель получает ноту | читается после своей записи; правка во время команды затирается, ошибка разбора молча | agent.py:1696, 1843, 1006-1047 → lib.rs:228-231, 507, 638-647 | L |
| 3 | `{"items": [...]}`, indent=1, системного промпта в файле нет | плоский массив, indent=2, `system` — первый элемент | agent.py:997, 340-345; providers.py:913 → lib.rs:215-218, 266-291 | M |
| 4 | `repair_tool_pairs` + `NO_RESULT` при resume и при 400 UNPAIRED | нет; при этом транскрипт с неподшитыми вызовами пишется до исполнения | agent.py:962-971, 1739-1740 → lib.rs:507 | M |
| 5 | `handle_refusal`: ход `stopped_refusal`, ничего не сохраняется | нет разбора отказа | agent.py:974-993, 1784-1788 → — | M |
| 6 | Отмена: результат не модели, открытые вызовы закрываются, нота | результат попадает в транскрипт и в файл, затем `Err`; вызовы не закрываются | agent.py:1548, 1669-1678 → lib.rs:589-591, 604-638, 649-659 | M |
| 7 | Результат инструмента `$ cmd` + объединённый вывод + `[exit N, X.Xs]` | блок `command/outcome/exit_code/stdout/stderr`, потоки раздельно | agent.py:1564-1570 → lib.rs:593-608 | M |
| 8 | Полный вывод в файл `out/tNNN_cK.txt`, маркер с числом символов и путём | файла нет, маркер `…`, лимит 32 KiB на поток | agent.py:540-547, 1487-1488, 1555-1570 → fh-shell:99, 342-384; lib.rs:585-587 | M |
| 9 | Схема инструмента: обязательный `description` + инструкция, `additionalProperties: false` | нет параметра; лишние поля игнорируются | agent.py:273-295 → lib.rs:176-192 | S |
| 10 | Описание инструмента: bash, объединённый вывод, nohup, рабочий каталог | краткое описание PowerShell без этих деталей | agent.py:298-318 → fh-shell:129-140 | S |
| 11 | `prompt.md`: `Tool: bash.` + как смотреть картинку | `Tool: shell (PowerShell 7 on Windows).`, абзац про картинку удалён | prompt.md:3,5 (обе стороны) | S |
| 12 | Статусная строка содержит `\| $cost`, счётчики копятся по сессии | цены нет; `turn`/токены сбрасываются каждый прогон | agent.py:1590-1596, 1372-1379, 1702 → lib.rs:884-911, 296-301 | M |
| 13 | `max_turns=1000`, `null` = без предела | `100` по умолчанию, `u32` | agent.py:215, 1691-1692 → main.rs:72-73, lib.rs:310 | S |
| 14 | `max_turns` и overflow — статусы (exit 0), отмена — статус `cancelled`, ошибка — exit 1 | всё `Err`, exit 4/5 | agent.py:1637, 1691-1694, 1721-1773 → lib.rs:446-454, 649-668; main.rs:1525-1530 | M |
| 15 | 5 повторов стрима + 4 запроса, база 0.2 с с джиттером, `retry_after` как есть | 2 повтора, база 300 мс, `retry-after` ≤ 5 с, только транспорт | agent.py:224-225, 659-660, 1156-1188, 1324-1336 → fh-providers:811-830 | L |
| 16 | `NON_RETRYABLE_CODES` (19 кодов), `USAGE_LIMIT_CODE`, overflow не повторяются | нет; квоты и невалидный ключ повторяются | agent.py:80-89, 1165, 1281 → fh-providers:814-816 | M |
| 17 | `failure_text`: 401/402/403/404/413/429/5xx → объяснение и что делать; `error_detail`/`_innermost` | `HTTP code: body[:500]` | agent.py:1207-1243, 615-656 → fh-providers:174; main.rs:1525 | M |
| 18 | Очередь сообщений и steering внутри хода | очередь только между прогонами в TUI | agent.py:828-868, 1698-1701 → app.rs:150-160, 307-314 | L |
| 19 | Сжатие включается из `config.json`; `model_overrides`; запрос сводки с ограничением выхода; архив и защита от гонки | код есть, но настройка не читается; запрос сводки без ограничения выхода, refusal не ловится, архива нет, usage не учтён | compaction.py:13, 90-104; agent.py:1393-1484 → lib.rs:678-835, compaction.rs, config.rs:21-47 | M |
| 20 | `estimate_tokens`/`text_size`/`viewed_images`/`strip_image_parts`/`strip_reasoning_items`/`truncate_middle` | нет ничего; отвергнутая API картинка навсегда ломает контекст | agent.py:390-416, 479-529, 540-547, 1741-1763 → — | M |
| 21 | `max_cost_usd`, `progress_updates` | нет | agent.py:1693-1694, 1687, 1707-1712 → — | S |
| 22 | `timeout_s` проверяется (число, 1..86400), текст «nothing was run»; неизвестный инструмент → `unknown tool {name}` | `as_u64` без диапазона; любое имя исполняется как shell | agent.py:1497-1502, 374-384, 1835 → lib.rs (разбор аргументов), 524, 550 | S |

## 8. Чего нет вообще

- `handle_refusal` и весь протокол отказа классификатора (`stopped_refusal`, «nothing was kept or run»).
- `repair_tool_pairs`, `open_calls`, `NO_RESULT`, `UNPAIRED`, `interrupted()`.
- Предохранитель пустого ответа (`empty_replies`, 3 попытки).
- `load_transcript_if_edited` как протокол: чтение до записи, дописывание хвоста, нота модели,
  `transcript.last_good.json`, откат при отказе API (`transcript_revert`).
- Steering и очередь внутри хода (`queue_message`, `steered`, `unqueue`, `take_pending`, `take_inbox`).
- `estimate_tokens`, `text_size`, `viewed_images`, `strip_image_parts`, `strip_reasoning_items`, `truncate_middle`,
  `image_size`, `IMAGE_TOKENS_EST`.
- Каталог `out/` с файлами вывода команд (`out_path`, `tNNN_cK.txt`) — модели нечего дочитывать.
- `NON_RETRYABLE_CODES`, `USAGE_LIMIT_CODE`, `refused_here`, `network_error`, `connection_failure`, `_gave_up`,
  `failure_text`, `error_detail`, `_innermost`, `retry_budget_s`, `unbounded_connection_retries`, `fallback_http`.
- `stream_max_retries` (повтор после обрыва стрима) — есть только транспортные повторы установки соединения.
- `max_cost_usd` / `stopped_max_cost`; `progress_updates` / `Reminder`.
- Статусы `stopped_max_turns` / `stopped_max_cost` / `stopped_usage_limit` / `stopped_refusal` / `context_full`
  (у нас всё это `Err`).
- Цена в статусной строке (`PRICING`, `pricing_per_token`, `cost_usd`, `cost_known`, `long`-тарифы).
- Колбэки `pre_bash_hook` / `post_bash_hook` (agent.py:1508-1511, 1550-1554).
- Блокировка сессии `_session_lock` / `SessionBusy` (agent.py:1572-1587).
- `compaction` из `config.json`, `model_overrides`, архив сводки, учёт usage сводки.

## 9. Как перепроверить

```powershell
# 1. Снимок порта
Get-FileHash crates\fh-core\src\lib.rs, crates\fh-core\src\compaction.rs, crates\fh-shell\src\lib.rs -Algorithm SHA256
(Get-Content crates\fh-core\src\lib.rs).Count

# 2. Что модель видит как инструмент
Select-String -Path crates\fh-core\src\lib.rs -Pattern "fn shell_tool" -Context 0,16
Select-String -Path crates\fh-shell\src\lib.rs -Pattern "pub fn tool_description" -Context 0,11

# 3. Чего нет
Select-String -Path crates\*\src\*.rs -Pattern "repair_tool_pairs|strip_image_parts|estimate_tokens|handle_refusal|NON_RETRYABLE|failure_text|stopped_"
# ожидаемо: пусто

# 4. Эталон
Select-String -Path upstream\src\freehand\runtime\agent.py -Pattern "def tool_specs|def run_turn|def status_line|def compact_context|def handle_refusal|def repair_tool_pairs"
git -C upstream log -1 --format="%H"
```

Ограничение аудита: это статическое сравнение кода и текстов, а не прогон обеих реализаций. Эталон на Windows
нативно не запускается (`freehand` требует POSIX bash), поэтому доказательство — цитаты `путь:строка`, а не
сравнение трасс. Во время аудита рабочее дерево порта менялось параллельно; при расхождении номеров строк
сверяйтесь с якорями и хешами из раздела «Снимок».
