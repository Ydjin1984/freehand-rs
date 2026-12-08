# freehand-rs

Русскоязычный порт агентного харнеса [Freehand](https://github.com/microsoft/FreeHand) (MIT, Microsoft Research) на Rust — **нативная сборка для Windows**, без Python, WSL и Git Bash.

> Freehand даёт модели около 200 слов описания среды, один инструмент `shell` и полный контроль над собственным контекстом. Всё остальное решает модель. Портируем поведение, а не только интерфейс.

**Оригинал:** [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — Python-версия, MIT, Microsoft Research (AgentOpt series).
**Карта проекта:** [PROJECT_MAP.md](PROJECT_MAP.md) — с чего начинать любую задачу.
**План порта:** [PLAN.md](PLAN.md) — контракты, волны, сроки, критерии готовности.
**Макет TUI:** [docs/tui-reference.md](docs/tui-reference.md) — единственный эталон интерфейса терминала (W3).
**Правила для агентов:** [AGENTS.md](AGENTS.md).

## Статус

**W0 закрыт.** Workspace `fh-core` / `fh-i18n` / `fh-cli`, локализация (ru/en), CLI `fh doctor` и `fh plan`, CI на Windows: stable и MSRV 1.85 — оба джоба зелёные. Агентный цикл ещё не перенесён — это W1.

Релизного ZIP пока нет: он появится по итогам M1. Проверка ZIP будет раздельной — `fh --version` без PowerShell 7, затем `fh -p` с установленным PowerShell 7 и доступным провайдером.

```mermaid
flowchart LR
  A["W0 каркас · готово"] --> B["W1 ядро агента"]
  B --> C["W2 сессии и снапшоты"]
  C --> D["W3 TUI"]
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
| W1 | агентный цикл, `openai-chat`, инструмент `shell` на `pwsh`, `-p`/`--json` | не начато |
| W2 | сессии, undo, импорт Python-сессии | не начато |
| W3–W5 | TUI, провайдеры, MCP/ACP | не начато |
| W6–W9 | web, workbench, desktop, установщик | не начато |

## Требования

| Что | Зачем | Обязательно |
|---|---|---|
| Windows 10/11 x64 | целевая платформа | да |
| Rust 1.85+ | только для сборки из исходников | для сборки |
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

Язык интерфейса — русский по умолчанию; переключение: `--lang en` или `FREEHAND_LANG=en`.

## Лицензия

MIT. Оригинал — © Microsoft Corporation; порт — © Ydjin1984. См. [LICENSE](LICENSE) и [NOTICE](NOTICE).
