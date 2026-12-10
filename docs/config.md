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

Если в дереве проекта конфигов нет (например, `free` запущен из домашнего каталога или из диска без проекта), берутся домашние: `%USERPROFILE%\.freehand-rs\models.json` и `default-model.json`. Так программа работает из любого каталога; проектные файлы, когда они есть, важнее домашних.

## Состояние интерфейса

Последние выбранные настройки TUI хранятся не в проекте, а в каталоге данных: `%USERPROFILE%\.freehand-rs\config.json` (`FREEHAND_HOME` переопределяет). Файл пишется атомарно при каждом изменении.

| Поле | Что помнит |
|---|---|
| `model` | последняя выбранная модель (флаг `--model` важнее) |
| `effort` | последний уровень reasoning (`low`/`medium`/`high`) |
| `thinking` | режим thinking |
| `vim` | vim-режим |
| `mouse` | захват мыши |
| `color` | цветное оформление (`/theme`) |
| `trust` | политика доверия к `AGENTS.md` |
| `elevate` | перезапуск с правами администратора |

Сохранённая модель применяется только если она есть в текущем `models.json`; иначе берётся модель по умолчанию.

## Сжатие контекста

Ключ `compaction` в том же `config.json` включает скользящие сводки разговора — как `compaction` в оригинале. По умолчанию **выключено**: без настройки порт ничего не решает за модель.

```json
{
  "compaction": {
    "enabled": true,
    "threshold_tokens": 120000,
    "reserve_tokens": 16384,
    "keep_recent_tokens": 20000,
    "model_overrides": {
      "anthropic-messages/claude-sonnet-4-20250514": { "keep_recent_tokens": 32000 }
    }
  }
}
```

| Поле | По умолчанию | Что делает |
|---|---|---|
| `enabled` | `false` | Включает сжатие |
| `threshold_tokens` | нет | Порог срабатывания; если задано окно контекста модели, действует `min(threshold, window - reserve)` |
| `reserve_tokens` | `16384` | Запас ниже окна контекста |
| `keep_recent_tokens` | `20000` | Сколько последних токенов оставить нетронутыми |
| `model_overrides` | — | Бюджеты для пары `провайдер/модель`, перекрывают общие |

Когда контекст перевалил порог (или API ответил «контекст не помещается», статус 413/`context_length_exceeded`), начало разговора сворачивается в сводку, а свежие сообщения остаются как были. Новое первое сообщение начинается с `The conversation history before this point was compacted into the following summary:`. Если сводка не уменьшает контекст, разговор не меняется, а причина попадает в событие `compaction_failed`. Неверное значение ключа — ошибка запуска с кодом 2.

События для внешнего NDJSON: `compaction_started`, `compaction`, `compaction_failed`; в TUI и CLI видно строку «Контекст сжат: N → M токенов».

## Резервная модель

Если провайдер отвечает 5xx или сеть недоступна, можно переключиться на другую модель из списка:

```json
{
  "defaultModel": { "provider": "deepseek-anthropic", "model": "deepseek-flash" },
  "fallback": [
    "deepseek-anthropic/deepseek-flash",
    "deepseek-abliterated/munito/deepseek-v4.1-flash-1017-abliterated"
  ]
}
```

Берётся первая модель списка, отличная от текущей; задача повторяется один раз. В TUI и CLI появится строка «Провайдер недоступен, переключаюсь на …». `free status` показывает `fallback:`.

## Приоритет

1. Флаги CLI: `--model`, `--api-base`, `--api-key-env`.
2. Переменные окружения: `FREEHAND_MODEL`, `FREEHAND_API_BASE`, `OPENAI_CHAT_API_BASE`, ключ из `--api-key-env`.
3. `default-model.json` / `model-config.json` — для названной там модели.
4. Провайдер и модель из `models.json` — свой `baseUrl`, `api` и ключ для каждой модели.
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

`contextWindow`, `pricing`, `baseUrl`, `api` и ключ — свойства выбранной модели: в `default-model.json` они относятся только к названной там модели. Смена модели (`/model`, Alt-P, `--model`, резервная модель) берёт их у новой модели из `models.json` — запрос уходит на её провайдера, даже если в `default-model.json` записан другой шлюз. `--api-base` по-прежнему важнее каталога, а `--context-window <N>` фиксирует окно и от смены модели не меняется.

Блок `compat` описывает совместимость API; пишется у провайдера, у модели или в `defaultModel` (приоритет: `defaultModel` → модель → провайдер):

```json
"compat": {
  "supportsReasoningEffort": false,
  "supportsDeveloperRole": false,
  "thinkingFormat": "qwen-chat-template",
  "forceAdaptiveThinking": true
}
```

`supportsReasoningEffort: false` убирает `reasoning_effort` из запроса: локальные llama.cpp и прокси к ним отвечают на него `400`. `reasoning: false` у модели делает то же. Остальные поля читаются по pi-схеме; роль сообщений всегда `system`.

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
