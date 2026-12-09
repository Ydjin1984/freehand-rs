# Аудит паритета: контекст первого сообщения

Эталон: `upstream`, commit `67dfee3` (`E:\freehand-rs\upstream`, только чтение).
Порт: `crates/` (`E:\freehand-rs`, рабочая копия на момент аудита).

Предмет: всё, что МОДЕЛЬ видит в первом сообщении — блок `<context>` и системный промпт.
Сравнение побайтовое: обе стороны запущены на одной машине (`Windows`, `E:\freehand-rs`) и на одной
фикстуре с `AGENTS.md` и skills; дословные дампы — в приложениях A–D.

Шкала: **S** — расходится текст/формат, правка на строку; **M** — расходится поведение (что попадает
в контекст, в каком порядке, при каких условиях), обход есть; **L** — функциональности нет вовсе либо
она несовместима по контракту.

> Оговорка о номере строк. В задании указано «956 строк» для `session.py`; фактически в commit `67dfee3`
> файл содержит **1087** строк, а номера функций совпадают с заданием: `environment()` — `session.py:980`,
> `skills()` — `session.py:1030`, `context_block()` — `session.py:1052`.

> Оговорка о сборке. Во время аудита `crates/fh-core` не компилировался из-за незавершённой чужой правки
> (`crates/fh-core/src/compaction.rs:325`, ошибка `E0308`, файл не входит в commit). Дампы порта получены
> сборкой байт-идентичной копии `context.rs` и `prompt.md` из `HEAD`: SHA-256 совпадают
> (`context.rs` — `A63508DB…7EE17`, `prompt.md` — `3A67A959…535F64`), сами файлы в рабочей копии не
> изменены (`git diff --quiet` — код 0). Остальной код порта, попавший под аудит (`config.rs`, `lib.rs`,
> `app.rs`), читался из рабочей копии.

## 0. Что куда уходит

```mermaid
flowchart TD
  subgraph UP["Эталон: freehand (Python)"]
    U1["session.context_block(cwd, max_chars=40000, project, mcp_names)"] --> U2["environment()<br/>cwd / os / shell / date / git repo"]
    U1 --> U3["user_file(): $FREEHAND_HOME/AGENTS.md"]
    U1 --> U4["project_files(): AGENTS.md / CLAUDE.md от корня репо к cwd"]
    U1 --> U5["skills(): home/skills + {repo,cwd}/{.agents,.freehand}/skills"]
    U1 --> U6["mcp.note(): &lt;mcp_servers&gt; из settings.mcp_servers"]
    U1 --> U7["&lt;context&gt; … &lt;/context&gt; + два перевода строки"]
    U7 --> U8["ui.py: text = context_block + text<br/>system prompt = prompt.md + INTERACTIVE_NOTE + progress"]
  end
  subgraph PT["Порт: freehand-rs (Rust)"]
    P1["fh_core::context_block(cwd, home, include_project, mcp)"] --> P2["environment()<br/>cwd / os / shell / date / git repo"]
    P1 --> P3["home()/AGENTS.md"]
    P1 --> P4["project_instructions(): AGENTS.md / CLAUDE.md"]
    P1 --> P5["skills(): те же корни"]
    P1 --> P6["&lt;mcp&gt; из mcp.json репозитория"]
    P1 --> P7["&lt;context&gt; … &lt;/context&gt; + два перевода строки"]
    P7 --> P8["lib.rs: first = context + task<br/>system prompt = include_str!(prompt.md)"]
  end
```

Каркас совпадает: обе стороны склеивают `<context>` с текстом первой реплики пользователя в ОДНО
сообщение и обе завершают блок двумя `\n` (`upstream/src/freehand/session.py:1075` /
`crates/fh-core/src/context.rs:43`; склейка: `upstream/src/freehand/ui.py:1943` и
`upstream/src/freehand/control.py:685` / `crates/fh-core/src/lib.rs:273`). Дальше — только расхождения.

## 1. `<environment>`

Поля, их порядок и разделитель `\n` совпадают: `cwd`, `os`, `shell`, `date`, и `git repository` только
при наличии репозитория (`upstream/src/freehand/session.py:980-989` /
`crates/fh-core/src/context.rs:46-58`). Формат трёх из пяти полей — другой.

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 1.1 | `os: {system} {platform.release()} ({platform.machine()})` → `os: Windows 10 (AMD64)` | `os: {os_name} ({ARCH})`, где `ARCH = std::env::consts::ARCH` → `os: Windows (x86_64)`; версии ОС нет | `upstream/src/freehand/session.py:982`, `:984` / `crates/fh-core/src/context.rs:47`, `:60-67` | **S** |
| 1.2 | `shell: {Path($SHELL).name или "sh"} (commands run in bash -lc)` → на этой машине `shell: sh (commands run in bash -lc)` (SHELL не задан) | `shell: pwsh (commands run in PowerShell)` — константа | `upstream/src/freehand/session.py:983-984` / `crates/fh-core/src/context.rs:51` | **S** (намеренно; правило 2 `AGENTS.md`: модели сообщается фактическая оболочка) |
| 1.3 | `date: {time.strftime('%Y-%m-%d')}` — **локальная** дата | `date:` из `SystemTime` (epoch UTC) + `civil_from_days` — **UTC**; при местном времени 00:00–05:00 (UTC+5) модель получает вчерашнюю дату | `upstream/src/freehand/session.py:985` / `crates/fh-core/src/context.rs:52`, `:69-76` | **M** |
| 1.4 | корень ищется `git -c core.fsmonitor=false rev-parse --show-toplevel` (`GIT` — `session.py:932`): понимает gitfile/worktree/submodule, `GIT_DIR`, потолок; и **не** запускает `core.fsmonitor` из репозитория | обход вверх по `current.join(".git").exists()`: любой каталог `.git` (даже не репозиторий) даёт строку `git repository:`; worktree с `.git`-файлом — тоже сработает, а ложное срабатывание — нет | `upstream/src/freehand/session.py:935-941` / `crates/fh-core/src/context.rs:91-101` | **M** |
| 1.5 | `cwd: {cwd}` — `str(Path)`, как передан | `cwd: {cwd.display()}` — то же представление на Windows; канонизации нет ни там, ни там | `upstream/src/freehand/session.py:984` / `crates/fh-core/src/context.rs:49` | — отличия нет |
| 1.6 | порядок частей и `\n`-разделитель | то же | `upstream/src/freehand/session.py:984-988` / `crates/fh-core/src/context.rs:48-56` | — отличия нет |

## 2. `context_block()`: порядок частей, лимит, `project=False`

Порядок в эталоне: `<environment>` → `<user_instructions>` → `<project_instructions>` (от корня репо к cwd)
→ `<skills>` → `<mcp_servers>` (`upstream/src/freehand/session.py:1058-1074`).
В порте: `<environment>` → `<user_instructions>` → `<project_instructions>` → **`<mcp>`** → `<skills>`
(`crates/fh-core/src/context.rs:11-41`). Проверено запуском: теги идут `environment`, `mcp`, `skills`
(приложение C).

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 2.1 | `<skills>` идёт **перед** нотой MCP | `<mcp>` идёт **перед** `<skills>` | `upstream/src/freehand/session.py:1066-1074` / `crates/fh-core/src/context.rs:23-41` | **M** |
| 2.2 | тег `<mcp_servers>`, текст: `MCP servers the person has set up, reached from bash: \`{command} tools <server>\` lists a server's tools, \`{command} tools <server> <tool>\` shows one with its input schema, and \`{command} call <server> <tool> '<JSON arguments>'\` calls it.` где `command = own_command() + " mcp"` (`freehand mcp` либо `'<python>' -m freehand mcp`) | тег `<mcp>`, текст: `MCP servers are configured. List tools: fh mcp tools <server>. Call: fh mcp call <server> <tool> '<json>'.` — нет строки про `<tool>` со схемой, нет `-m`, имя бинаря другое | `upstream/src/freehand/mcp.py:459-464`, `upstream/src/freehand/session.py:1074`, `:1078-1087` / `crates/fh-core/src/context.rs:29-31` | **M** |
| 2.3 | при превышении `max_chars=40000` к тексту добавляется `"\n…[truncated; full file: {f}]"`, и модель знает, что файл обрезан и где лежит полный (проверено: приложение D) | текст молча режется до 40 000 символов, маркера нет — модель считает файл полным | `upstream/src/freehand/session.py:1063-1064` / `crates/fh-core/src/context.rs:103-110` (обрезка) | **M** |
| 2.4 | `max_chars` применяется к каждому файлу инструкций (user и project), до `.strip()` | `MAX_FILE_CHARS` применяется в `read_instructions` к обоим видам файлов, тоже до `trim()`; семантика счёта та же (code points vs `chars()`) | `upstream/src/freehand/session.py:1052`, `:1062-1065` / `crates/fh-core/src/context.rs:7`, `:15-21`, `:108`, `:137-143` | — отличия нет |
| 2.5 | файл читается `errors="replace"`: не-UTF-8 байты заменяются на U+FFFD, текст **попадает** в контекст | `std::fs::read_to_string(...).ok()?` — при не-UTF-8 файл **пропускается целиком** | `upstream/src/freehand/session.py:1062` / `crates/fh-core/src/context.rs:107` | **M** |
| 2.6 | решение о доверии — **по папке**: `trust(cwd)` смотрит `projects[project_key]` в `config.json`, ключ = git root или папка; при `None` спрашивает; выбор фиксируется один раз при создании сессии в её `config.json` (`project_instructions`) | решение **глобальное**: `config.trust == Trust::Always` → `include_project=true`; иначе проект выключен **для всех** папок; по умолчанию `Trust::Always` (доверять всему), вопроса нет | `upstream/src/freehand/session.py:944-954`, `:957-963`, `:585-591` / `crates/fh-store/src/config.rs:10-18`, `:20-62`, `crates/fh-cli/src/main.rs:1420`, `crates/fh-tui/src/app.rs:1942` | **L** |
| 2.7 | имена MCP-серверов — из настроек человека: `settings.get("mcp_servers")` (`~/.freehand/config.json`), причём без `command`/`url` сервер отбрасывается | имена — из **файла репозитория** `mcp.json` (`mcpServers`) в найденном корне проекта; репозиторий управляет текстом, который видит модель | `upstream/src/freehand/mcp.py:57-60`, `upstream/src/freehand/session.py:1072` / `crates/fh-store/src/workspace.rs:207`, `:354-363`, `crates/fh-cli/src/main.rs:1412-1416` | **L** |
| 2.8 | при `project=False` остаются `environment`, `user_instructions`, skills из `home/skills`, нота MCP; проектные `AGENTS.md` и проектные skills выпадают | то же самое | `upstream/src/freehand/session.py:1058-1074` / `crates/fh-core/src/context.rs:10-41`, `:154-162` | — отличия нет |
| 2.9 | обёртка `"<context>\n" + "\n".join(parts) + "\n</context>\n\n"` | байт-в-байт то же | `upstream/src/freehand/session.py:1075` / `crates/fh-core/src/context.rs:43` | — отличия нет |
| 2.10 | домашний каталог: `auth.home()` = `FREEHAND_HOME` или `Path.home()/".freehand"` | `fh_store::home()` = `FREEHAND_HOME` или `%USERPROFILE%\.freehand-rs`; переменная уважается так же, каталог по умолчанию другой (правило 5) | `upstream/src/freehand/runtime/auth.py:57-58`, `upstream/src/freehand/session.py:992-995` / `crates/fh-store/src/lib.rs:69-74` | **S** (намеренно; в тексте отличается атрибут `path=`) |

## 3. `skills()`

Корни поиска совпадают дословно: `home/skills`, затем для `dict.fromkeys([git_root(cwd) or cwd, cwd])` —
`{.agents,.freehand}/skills`; проектные корни только при `project=True`
(`upstream/src/freehand/session.py:1020-1027` / `crates/fh-core/src/context.rs:154-162`; проверено —
приложение C). Формат строки `- {name}: {description} ({path})` и вводный текст `<skills>` тоже совпадают
байт-в-байт (`session.py:1068-1070` / `context.rs:35-41`). Расходится разбор SKILL.md и порядок.

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 3.1 | порядок = порядок обхода: сначала `home/skills` (в нём `sorted(glob("*/SKILL.md"))`), затем корни проекта; `dict` сохраняет место первого вхождения, поэтому проектная skill заменяет одноимённую «на месте»: `alpha, beta, zeta, empty, gamma` | явный `out.sort_by(name)` → **глобальный алфавитный** порядок: `alpha, alpha, beta, gamma, zeta` | `upstream/src/freehand/session.py:1033-1043` / `crates/fh-core/src/context.rs:190` | **M** |
| 3.2 | одна запись на имя: «a later directory (the project's) replaces an earlier one (the person's)» | дубликаты не схлопываются: в `<skills>` попадают обе записи `alpha` — из `home` и из проекта | `upstream/src/freehand/session.py:1033`, `:1040` / `crates/fh-core/src/context.rs:163-190` | **M** |
| 3.3 | `disable-model-invocation: true/yes/1` в front matter прячет skill от модели (оставляя её как slash-команду) | поле не читается вовсе; такая skill попадает в `<skills>` | `upstream/src/freehand/session.py:1046-1049`, `:1042`, `:1066` / `crates/fh-core/src/context.rs:194-220` | **M** |
| 3.4 | front matter: кавычки снимаются, продолжение строки отступом, `key: >`/`|`/`>-`/`|-` — блочные скаляры | только `key: value` в одной строке (плюс `trim_matches` кавычек): `description: >` даёт описание `>` (проверено: приложение C — `beta: >` вместо `Cut a release carefully`) | `upstream/src/freehand/session.py:998-1017` / `crates/fh-core/src/context.rs:194-220` | **M** |
| 3.5 | описание нормализуется: `" ".join(description.split())[:500]` | описание выдаётся как есть — многострочное ломает строку `<skills>`, длина не ограничена | `upstream/src/freehand/session.py:1041` / `crates/fh-core/src/context.rs:184`, `:39` | **S** |
| 3.6 | `name = meta.get("name") or f.parent.name`: пустое `name:` → имя каталога, skill попадает в контекст | пустая строка не заменяется именем каталога; `if !name.is_empty()` → skill **молча выпадает** (в фикстуре `empty` пропал) | `upstream/src/freehand/session.py:1040` / `crates/fh-core/src/context.rs:179-185` | **S** |
| 3.7 | front matter читается из первых 8000 символов файла | файл читается целиком (парсится только начало) — на результат не влияет, на больших skill-файлах лишние чтения | `upstream/src/freehand/session.py:1037` / `crates/fh-core/src/context.rs:175` | **S** |
| 3.8 | не-UTF-8 SKILL.md → `errors="replace"`, skill остаётся | `read_to_string` → `continue`, skill пропадает | `upstream/src/freehand/session.py:1037` / `crates/fh-core/src/context.rs:175-177` | **S** |
| 3.9 | строка списка `- {name}: {description} ({path})`, вводный текст `<skills>` | байт-в-байт то же | `upstream/src/freehand/session.py:1068-1070` / `crates/fh-core/src/context.rs:35-41` | — отличия нет |

## 4. Системный промпт

`git diff --no-index` двух файлов даёт ровно две изменённые строки из семи:

```diff
-Tool: bash.
+Tool: shell (PowerShell 7 on Windows).
…
-… so you can stay more focused and do better work. To view an image, add it as {image_part} to {transcript_path}; you will see it on the next turn.
+… so you can stay more focused and do better work.
```

Остальные пять строк совпадают дословно (`upstream/src/freehand/prompt.md:1-7`,
`crates/fh-core/src/prompt.md:1-7`). Но системный промпт не равен файлу: эталон дописывает к нему блоки.

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 4.1 | `Tool: bash.` | `Tool: shell (PowerShell 7 on Windows).` | `upstream/src/freehand/prompt.md:3` / `crates/fh-core/src/prompt.md:3` | **S** (намеренно; правило 2) |
| 4.2 | есть фраза о просмотре изображений: `To view an image, add it as {image_part} to {transcript_path}; you will see it on the next turn.`; `{image_part}` подставляет провайдер форматом своего API | фразы нет; при этом подстановка `{image_part}` в коде осталась и даёт литерал `"(image)"` — мёртвая ветка | `upstream/src/freehand/prompt.md:5`, `upstream/src/freehand/runtime/agent.py:917-920` / `crates/fh-core/src/prompt.md:5`, `crates/fh-core/src/lib.rs:266` | **M** |
| 4.3 | интерактивная сессия дописывает `INTERACTIVE_NOTE`: `\nThis is an interactive session with a person. A reply without a tool call ends your turn and is shown to them; their next message continues the session.\n` | блока нет ни в TUI, ни в CLI | `upstream/src/freehand/session.py:43-45`, `:583` / `crates/fh-core/src/prompt.md` (нет) | **M** |
| 4.4 | веб/desktop-сессия дописывает `DISPLAY_NOTE` (`\n## Displaying images\n\n…![description](path/to/image.png)…`) | блока нет; веб-интерфейса у порта нет | `upstream/src/freehand/session.py:34-42`, `:582` / — | **M** (нужен при переносе web) |
| 4.5 | при `progress_updates` (в интерактивной сессии по умолчанию `True`) дописывается `progress.PROMPT` — 9 строк про короткие апдейты и напоминание `REMINDER` по тишине | ничего похожего; в порте нет ни блока, ни напоминаний | `upstream/src/freehand/runtime/progress.py:7-19`, `upstream/src/freehand/runtime/agent.py:921-922`, `upstream/src/freehand/session.py:557` / — | **M** |
| 4.6 | `{transcript_path}` заменяется реальным путём `transcript.json` сессии | то же (`AgentConfig.transcript_path`) | `upstream/src/freehand/runtime/agent.py:919` / `crates/fh-core/src/lib.rs:266` | — отличия нет |
| 4.7 | промпт хранится файлом в каталоге сессии (`sessions/<id>/prompt.md`) и перечитывается при старте/смене API — человек может его отредактировать и получить изменённый промпт на следующем запуске | промпт — константа `include_str!("prompt.md")`, из сессии не читается и не редактируется | `upstream/src/freehand/session.py:583`, `upstream/src/freehand/runtime/agent.py:910-920`, `:1616` / `crates/fh-core/src/lib.rs:38`, `:121` | **S** |

## 5. `hooks.py`, `usercommands.py`, `suggestions.py`, `inputs.py`

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 5.1 | `hooks.py` — lifecycle-хуки `on_session_start`, `pre_bash`, `post_bash`, `post_turn`; конфиг **только** в `~/.freehand/config.json` (никогда из репозитория); событие — JSON в stdin; ненулевой выход `pre_bash` блокирует команду и возвращает причину модели | аналога нет: в `crates/` нет ни одного упоминания событий хуков (проверено поиском: 0 совпадений `pre_bash|post_bash|post_turn|on_session_start`) | `upstream/src/freehand/hooks.py:1-14`, `:25`, `:100-113` / — | **L** |
| 5.2 | `usercommands.py` — сообщения-команды: встроенные `/init`, `/review`; свои `~/.freehand/commands/NAME.md` и `<repo>/.freehand/commands/NAME.md` (только в доверенной папке); skills как slash-команды; подстановка `$ARGUMENTS` (иначе аргументы дописываются в конец) | нет ни каталога команд, ни `$ARGUMENTS`, ни skills-как-команд; `/init` и `/review` захардкожены в TUI двумя константами без подстановки | `upstream/src/freehand/usercommands.py:1-8`, `:19-29`, `:32-38`, `:41-65`, `:68-90` / `crates/fh-tui/src/app.rs:1026`, `:1028`, `:1516-1517` | **L** |
| 5.3 | `suggestions.py` — один фоновый предсказатель следующей реплики человека (отдельный вызов модели, `PROMPT` из 5 строк, ≤160 символов, только публичный текст диалога); в контекст агента не входит | аналога нет | `upstream/src/freehand/suggestions.py:1-20`, `:30-36` / — | **L** (вне модельного контекста) |
| 5.4 | `inputs.py` — ввод: автодополнение `/`-команд и `@`-файлов (`git ls-files -z -co --exclude-standard`, иначе обход с `SKIP_DIRS`, ≤20000 файлов), распознавание путей изображений в тексте (в т.ч. `\u202f`) | автодополнения нет; изображения — только вставкой (Ctrl-V), распознавания путей в тексте нет | `upstream/src/freehand/inputs.py:1`, `:20-22`, `:29-30`, `:33-44`, `:71-105` / `crates/fh-tui/src/app.rs` (нет completion) | **M** |
| 5.5 | `!command` исполняется локально и не уходит модели | нет | `upstream/src/freehand/ui.py:1721`, `upstream/src/freehand/inputs.py:1` / — | **S** |

## 6. `/init` и генерация AGENTS.md

| # | Оригинал | У нас | Файл:строка | S/M/L |
|---|---|---|---|---|
| 6.1 | встроенная команда `init`: `write an AGENTS.md for this repository` + текст `Look through this repository and write an AGENTS.md at its root for coding agents that work here: how to set it up, build, lint and run the tests (the exact commands), how the code is laid out, and the conventions and rules that matter here. Keep it short and specific to this repository. If there is an AGENTS.md already, improve it rather than starting over.\n\n$ARGUMENTS` | `INIT_PROMPT` = `Explore this repository and write AGENTS.md at its root: purpose, architecture, entry points, build/test/lint commands, conventions and safety rules. Keep it concise and factual. Use the shell tool to inspect the files and write the file.` — нет «for coding agents», нет «improve it rather than starting over», добавлена подсказка про shell, `$ARGUMENTS` нет | `upstream/src/freehand/usercommands.py:20-24` / `crates/fh-tui/src/app.rs:1026`, `:1516` | **M** |
| 6.2 | `/review`: `Review my uncommitted changes (\`git diff\` and \`git diff --staged\`, and new files) as a careful reviewer would: bugs, missed cases, and anything that does not do what it seems to mean, most important first, each with the file and line. Do not change any file.\n\n$ARGUMENTS` | `REVIEW_PROMPT` = `Review the uncommitted changes in this repository. Inspect git diff and the affected files, then report correctness bugs, regressions, missing tests and risky changes, with file:line references. Do not change files unless asked.` — другой охват (`--staged` и новые файлы не названы), «unless asked» ослабляет запрет правок, добавлены тесты | `upstream/src/freehand/usercommands.py:25-28` / `crates/fh-tui/src/app.rs:1028`, `:1517` | **M** |
| 6.3 | `/init` доступен во всех интерфейсах как сообщение-команда: `usercommands.expand()` вызывается и в терминале, и в вебе, и в headless-прогоне, текст уходит модели вместе с аргументами | доступно только в TUI; в `fh` (headless) и в `fh mcp`/ACP-путях команды нет; аргументы не подставляются | `upstream/src/freehand/ui.py:1748`, `upstream/src/freehand/cli.py:606`, `upstream/src/freehand/server.py:689` / `crates/fh-tui/src/app.rs:1516`, `crates/fh-cli/src/main.rs` (нет `/init`) | **S** |

## 7. Сводка

```mermaid
pie showData
  title Расхождения по тяжести
  "S — текст/формат" : 11
  "M — поведение" : 17
  "L — функциональности нет" : 5
```

| Блок | S | M | L | Главное |
|---|---|---|---|---|
| `<environment>` | 2 | 2 | 0 | нет версии ОС; дата в UTC, а не локальная; git-корень — обход `.git`, а не `git rev-parse` |
| `context_block` | 1 | 4 | 2 | `<mcp>`/`<mcp_servers>` и порядок mcp↔skills; нет маркера обрезки; не-UTF-8 файл выбрасывается; доверие глобальное вместо пофайлового; `mcp.json` из репозитория |
| `skills` | 4 | 4 | 0 | дубликаты вместо замены, алфавитная сортировка, игнор `disable-model-invocation`, `description: >` ломает строку |
| Системный промпт | 2 | 4 | 0 | `Tool:` строка; потеряна фраза про изображения; нет `INTERACTIVE_NOTE`, `DISPLAY_NOTE`, `progress` |
| hooks / commands / suggestions / inputs | 1 | 1 | 3 | хуков, пользовательских команд и предсказателя нет |
| `/init`, `/review` | 1 | 2 | 0 | тексты промптов расходятся, доступно только в TUI |

Приоритет исправлений по влиянию на то, что видит модель: 2.2 (нота MCP — тег и текст), 2.3 (маркер
обрезки), 3.2–3.4 (дубликаты, сортировка, `disable-model-invocation`), 2.6–2.7 (доверие и источник MCP),
4.2–4.5 (блоки системного промпта).

## Приложение A. `environment()` эталона — дословно

Получено запуском `session.py:980-989` (код извлечён из файла и выполнен как есть) с `cwd=E:\freehand-rs`:

```
cwd: E:\freehand-rs
os: Windows 10 (AMD64)
shell: sh (commands run in bash -lc)
date: 2026-12-09
git repository: E:\freehand-rs
```

`repr`: `'cwd: E:\\freehand-rs\nos: Windows 10 (AMD64)\nshell: sh (commands run in bash -lc)\ndate: 2026-12-09\ngit repository: E:\\freehand-rs'`

## Приложение B. `environment()` порта — дословно

Получено вызовом `fh_core::context_block(Path::new(r"E:\freehand-rs"), home, false, &[])`:

```
cwd: E:\freehand-rs
os: Windows (x86_64)
shell: pwsh (commands run in PowerShell)
date: 2026-12-09
git repository: E:\freehand-rs
```

## Приложение C. Один и тот же `<context>` на общей фикстуре

Фикстура: `home/skills/{alpha,beta,zeta}`, `proj/.agents/skills/{alpha,empty,gamma}`, где `alpha` в `home`
помечен `disable-model-invocation: true`, `beta` использует `description: >`, у `empty` пустое `name:`;
`mcp_names=["context7"]`.

Эталон (`context_block`, хвост после `</project_instructions>`):

```
</project_instructions>
<mcp_servers>
MCP servers the person has set up, reached from bash: `'C:\Python313\python.exe' -m freehand mcp tools <server>` lists a server's tools, `'C:\Python313\python.exe' -m freehand mcp tools <server> <tool>` shows one with its input schema, and `'C:\Python313\python.exe' -m freehand mcp call <server> <tool> '<JSON arguments>'` calls it.
- context7
</mcp_servers>
</context>

```

Эталон, `<skills>`:

```
<skills>
Instructions the person keeps for particular kinds of task, one file each. Read a file when your task matches its description.
- alpha: Project alpha, replaces home one (…\proj\.agents\skills\alpha\SKILL.md)
- beta: Cut a release carefully (…\home\skills\beta\SKILL.md)
- zeta: No name given (…\home\skills\zeta\SKILL.md)
- empty: empty name (…\proj\.agents\skills\empty\SKILL.md)
- gamma: Gamma (…\proj\.agents\skills\gamma\SKILL.md)
</skills>
</context>

```

Порт, те же данные (`<mcp>` идёт перед `<skills>`, `alpha` дважды, `beta: >`, `empty` пропал):

```
<context>
<environment>
…
</environment>
<mcp>
MCP servers are configured. List tools: fh mcp tools <server>. Call: fh mcp call <server> <tool> '<json>'.
- context7
</mcp>
<skills>
Instructions the person keeps for particular kinds of task, one file each. Read a file when your task matches its description.
- alpha: Home alpha, spelled out (…\home\skills\alpha\SKILL.md)
- alpha: Project alpha, replaces home one (…\proj\.agents\skills\alpha\SKILL.md)
- beta: > (…\home\skills\beta\SKILL.md)
- gamma: Gamma (…\proj\.agents\skills\gamma\SKILL.md)
- zeta: No name given (…\home\skills\zeta\SKILL.md)
</skills>
</context>

```

## Приложение D. Обрезка файла инструкций на 40 000 символов

Файл `AGENTS.md` длиной 40 020 байт. Эталон — хвост секции:

```
…QQQQQ
…[truncated; full file: C:\Users\User\AppData\Local\Temp\fhaudit2\proj\AGENTS.md]
</project_instructions>
```

Порт — хвост секции (маркера нет, файл выглядит полным):

```
…QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ
</project_instructions>
```

## Приложение E. Где именно собирается `<context>` в порте

| Место | Что делает |
|---|---|
| `crates/fh-core/src/context.rs:10-44` | `context_block(cwd, home, include_project, mcp)` |
| `crates/fh-cli/src/main.rs:1417-1422` | headless-прогон: `context_block(&workdir, &home(), config.trust == Trust::Always, &mcp_names)` |
| `crates/fh-tui/src/app.rs:1939-1944` | TUI: тот же вызов перед первой репликой |
| `crates/fh-tui/src/app.rs:117-124` | `/skills`-список интерфейса (тот же `skill_list`, третье поле отбрасывается) |
| `crates/fh-core/src/lib.rs:273` | `let first = format!("{}{}", cfg.context, task);` — склейка, как `ui.py:1943` |
| `crates/fh-core/src/lib.rs:266` | подстановка `{transcript_path}` (и мёртвая `{image_part}` → `"(image)"`) |

