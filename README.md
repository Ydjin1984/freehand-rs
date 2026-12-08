# freehand-rs

Русскоязычный порт агентного харнеса [Freehand](https://github.com/microsoft/FreeHand) (MIT, Microsoft Research) на Rust — **нативная сборка для Windows**, без Python, WSL и Git Bash.

> Freehand даёт модели около 200 слов описания среды, один инструмент `shell` и полный контроль над собственным контекстом. Всё остальное решает модель. Портируем поведение, а не только интерфейс.

**Оригинал:** [microsoft/FreeHand](https://github.com/microsoft/FreeHand) — Python-версия, MIT, Microsoft Research (AgentOpt series).
**Карта проекта:** [PROJECT_MAP.md](PROJECT_MAP.md) — с чего начинать любую задачу.
**План порта:** [PLAN.md](PLAN.md) — контракты, волны, сроки, критерии готовности.
**Макет TUI:** [docs/tui-reference.md](docs/tui-reference.md) — эталон интерфейса терминала (W3).
**Правила для агентов:** [AGENTS.md](AGENTS.md).

## Статус

**W0 закрыт:** workspace, локализация (ru/en), CLI `fh doctor` / `fh plan`, CI на Windows, MSRV 1.85. Ядро агента ещё не перенесено — это W1. Контракты, сроки и приёмочный сценарий — в [PLAN.md](PLAN.md).

```mermaid
flowchart LR
  A["W0 каркас"] --> B["W1 ядро агента"]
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
| W1 | агентный цикл + `openai-chat` + `pwsh`-инструмент | не начато |
| W2–W5 | сессии, undo, TUI, провайдеры, MCP/ACP | не начато |
| W6–W9 | web, workbench, desktop, установщик | не начато |

## Сборка

Нужен Rust 1.85+ (проверено в CI на 1.85 и локально на 1.98) и Windows 10/11.

```powershell
cargo build --release
cargo run -- doctor
cargo run -- --help
```

Бинарь: `target\release\fh.exe`.

## Использование (каркас)

```powershell
fh --version          # версия и языки
fh doctor             # проверка окружения: pwsh, каталог данных, кодировка
fh plan               # краткий статус волн
```

## Лицензия

MIT. Оригинал — © Microsoft Corporation; порт — © Ydjin1984. См. [LICENSE](LICENSE) и [NOTICE](NOTICE).
