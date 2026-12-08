# Контракт 1: паритет Python и Rust

Здесь лежит воспроизводимая проверка того, что агентный цикл Rust ведёт себя так же, как Python-эталон, при одинаковых ответах провайдера.

## Как устроено

```mermaid
flowchart LR
  M["mock-провайдер (server.js): одинаковые SSE"] --> P["Python freehand (WSL)"]
  M --> R["fh (Rust, Windows)"]
  P --> NP["адаптер: bash → shell, model_call → turn_started"]
  R --> NR["адаптер: turn_finished отбрасывается"]
  NP --> C["compare.js: сравнение последовательности"]
  NR --> C
```

| Файл | Что содержит |
|---|---|
| `../mock-provider/server.js` | mock-провайдер: `/py/v1` отдаёт tool_call с `bash`, `/rs/v1` — с `shell`; второй ответ — текст `готово` |
| `python.jsonl` | события Python-эталона (`freehand -p … --json`, версия 0.1.3, WSL) |
| `rust.jsonl` | те же события от `fh` на том же mock |
| `compare.js` | адаптер и сравнение: нормализует имена, отбрасывает техническое, склеивает дельты |

## Запуск

```powershell
node tests\mock-provider\server.js            # 0.0.0.0:9099
node tests\parity\compare.js tests\parity\python.jsonl tests\parity\rust.jsonl
```

Python-прогон (WSL), при поднятом mock:

```bash
freehand -p "скажи hi" --provider openai-chat \
  --api-base http://<host-ip>:9099/py/v1 --model test-model \
  --api-key-env KIBBORG_API_KEY --json > python.jsonl
```

Rust-прогон (Windows):

```powershell
$env:OPENAI_API_KEY = "dummy"
.\target\release\fh.exe -p "скажи hi" --json --api-base http://127.0.0.1:9099/rs/v1 --model test-model --api-key-env OPENAI_API_KEY
```

## Что нормализуется

| Python | Rust | Правило |
|---|---|---|
| `session` | — | техническое, отбрасывается |
| `model_call` | `turn_started` | одно и то же |
| `tool_start` (`bash`) | `tool_started` (`shell`) | имя инструмента приводится к `shell` |
| `tool_end` (`"[exit 0, 0.1s]"`) | `tool_finished` (`exited`, `exit_code`) | исход и код извлекаются |
| `text` (одна дельта) | `text` (много дельт) | подряд идущие дельты склеиваются |
| `result` (`summary`) | `result` (`text`) | сравнивается текст |
| — | `turn_finished` | отбрасывается: аналога в Python нет |

## Текущий результат

`ПАРИТЕТ: совпадает` — последовательность `turn_started → tool_started(shell, "echo hi") → tool_finished(exited, 0) → turn_started → text("готово") → result("готово")` одинакова у обеих реализаций.

Ограничение: mock проверяет логику цикла и форму событий, а не реальный PowerShell. Реальное исполнение — отдельные тесты `fh-shell` (контракт 2).
