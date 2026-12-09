# Changelog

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
