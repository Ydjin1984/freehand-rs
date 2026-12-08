# Конфигурация проекта

Основные локальные файлы в корне проекта (не коммитятся, содержат ключи):

| Файл | Что задаёт |
|---|---|
| `models.json` | провайдеры, `baseUrl`, `api`, `apiKey` и список моделей |
| `default-model.json` | модель по умолчанию и её параметры |
| `model-config.json` | упрощённый default-model (можно с комментариями до `{`) |
| `settings.json` | `enabledModels` и уровни reasoning |
| `mcp.json` | MCP-серверы |

Шаблоны без ключей — в [config/](../config/): скопируй нужный файл в корень и заполни.

## Приоритет

1. Флаги CLI: `--model`, `--api-base`, `--api-key-env`.
2. Переменные окружения: `FREEHAND_MODEL`, `FREEHAND_API_BASE`, `OPENAI_CHAT_API_BASE`, ключ из `--api-key-env`.
3. `default-model.json` / `model-config.json`.
4. Провайдер и модель из `models.json`.
5. Встроенный `gpt-4o-mini`.

Поддержаны `api`: `openai-completions`/`openai-chat` (Chat Completions), `anthropic-messages` (Anthropic Messages, включая DeepSeek и Munito) и `openai-responses`/`responses` (Responses HTTP, без WebSocket). Copilot, Bedrock/Azure/Vertex пока нет.

## Пример models.json

```json
{
  "providers": {
    "davinchi": {
      "name": "DaVinchi",
      "baseUrl": "https://example.com/v1",
      "api": "openai-completions",
      "apiKey": "PUT_KEY_HERE",
      "models": [
        {
          "id": "Kibborg_Flash_v5.7",
          "name": "Kibborg Flash v5.7",
          "contextWindow": 262144,
          "maxTokens": 128000,
          "input": ["text", "image"],
          "pricing": { "input": 0.27, "output": 1.10, "cacheRead": 0.07 }
        }
      ]
    }
  }
}
```

`pricing` — доллары за миллион токенов; `cacheRead` — цена кэшированного входа. Без него `/usage` показывает `cost —`.

`default-model.json`:

```json
{
  "defaultModel": {
    "provider": "davinchi",
    "model": "Kibborg_Flash_v5.7",
    "baseUrl": "https://example.com/v1",
    "api": "openai-completions",
    "apiKey": "PUT_KEY_HERE",
    "contextWindow": 262144
  }
}
```

## Команды

```powershell
fh models        # список моделей и модель по умолчанию (без ключей)
fh mcp list      # список MCP-серверов из mcp.json
```

`settings.json` с `enabledModels` фильтрует `fh models`; шаблоны вида `davinchi/*` понимают суффикс `*`.

## Ключи

`fh login <provider> --api-key KEY` сохраняет ключ в `~/.freehand-rs/auth.json`; `fh logout <provider>` удаляет. Ключ из env/`models.json` имеет приоритет.

## Секреты

`models.json`, `default-model.json`, `model-config.json`, `settings.json` и `mcp.json` добавлены в `.gitignore`. Ключи остаются на машине. Если файл случайно попал в git — удали его из индекса и перевыпусти ключ; история git его уже содержит.

`model-config.json` читается снисходительно: строки до первого `{` (комментарии, `$(date)`) пропускаются, дальше нужен валидный JSON.

## MCP

Поддерживаются HTTP- и stdio-серверы (как `context7` или `command`+`args`): `fh mcp list`, `fh mcp tools <сервер> [инструмент]`, `fh mcp call <сервер> <инструмент> '<json>'`. Заголовки из `headers` подставляют `${ENV}` из окружения. Для stdio задаются `command`, `args` и `env`.

Если `mcp.json` не пуст, в `<context>` попадает `<mcp>`: имена серверов и команды `fh mcp tools`/`fh mcp call`. Модель вызывает их через `shell`, как обычные команды.
